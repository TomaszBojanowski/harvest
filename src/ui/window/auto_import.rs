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
use super::bar::{files_of_selected, selected_files};
use super::content::Scan;
use super::job::refused_text;
use super::shot_list::ShotList;
use crate::import::{Refused, badly_named_files, empty_files};
use crate::portal;
use crate::sources::Source;
use crate::ui::count;
use crate::ui::import_panel::badly_named_text;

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
#[derive(Clone, Debug, PartialEq, Eq)]
enum Asks {
    /// Another import or a deletion is under way.
    Busy,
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
        // Not shown during the work (D74), and not read: refused now, not
        // imported by itself once it is shown later.
        if self.import_is_running() || self.deletion_is_running() {
            self.refuse_to_import(path, &asks_text(Asks::Busy));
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
        // What deletions broken off left is being settled, also because
        // of this card: it is imported once that is written down.
        if self.settles() {
            return;
        }
        auto.waiting.borrow_mut().remove(path);
        // As the scan left them: only the new ones (D46, D48).
        let (files, _) = selected_files(list.shots(), &list.selection());
        if files == 0 {
            return;
        }
        let (empty, badly_named) = {
            let selection = list.selection();
            let selected = || files_of_selected(list.shots(), &selection);
            (empty_files(selected()).len(), badly_named_files(selected()))
        };
        let asks = what_asks(
            self.import_is_running() || self.deletion_is_running(),
            self.unfinished_of(&source).is_some(),
            empty,
            badly_named,
        );
        match asks {
            Some(asks) => self.refuse_to_import(path, &asks_text(asks)),
            None => self.start_import_of(&source, &list),
        }
    }

    /// The cards that waited for the settling of deletions broken off are
    /// imported, now that it is over.
    pub(super) fn import_waiting(&self) {
        let waiting: Vec<PathBuf> = self
            .imp()
            .auto_import
            .waiting
            .borrow()
            .iter()
            .cloned()
            .collect();
        for path in waiting {
            self.import_by_itself(&path);
        }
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
        read && imp.auto_import.waiting.borrow().contains(path)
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
fn what_asks(busy: bool, unfinished: bool, empty: usize, badly_named: Vec<String>) -> Option<Asks> {
    if busy {
        Some(Asks::Busy)
    } else if unfinished {
        Some(Asks::Unfinished)
    } else if empty > 0 {
        Some(Asks::Empty(empty))
    } else {
        (!badly_named.is_empty()).then_some(Asks::BadlyNamed(badly_named))
    }
}

fn asks_text(asks: Asks) -> String {
    match asks {
        Asks::Busy => gettext("Another import or a deletion is under way."),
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
        assert_eq!(what_asks(false, false, 0, vec![]), None);
        assert_eq!(what_asks(true, false, 0, vec![]), Some(Asks::Busy));
        assert_eq!(what_asks(false, true, 0, vec![]), Some(Asks::Unfinished));
        assert_eq!(what_asks(false, false, 2, odd()), Some(Asks::Empty(2)));
        assert_eq!(what_asks(true, true, 2, odd()), Some(Asks::Busy));
        assert_eq!(
            what_asks(false, false, 0, odd()),
            Some(Asks::BadlyNamed(odd()))
        );
    }

    #[test]
    fn each_reason_has_a_text_of_its_own() {
        let name = "P\u{fffd}.JPG";
        let texts = [
            Asks::Busy,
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
        assert!(texts[4].contains(name), "{}", texts[4]);
    }
}
