// SPDX-License-Identifier: GPL-3.0-or-later

//! Deleting the files of an import from its card (D56, D57;
//! docs/makiety/README.md, 09): the gate on the summary of the import and on
//! its details in the Log, the question, and the deletion on a thread of its
//! own. One at a time, and not during an import or a rename (D110). A
//! deletion that was broken off is settled at the start, or once its card is
//! in the reader.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::{gettext, ngettext};
use gtk::{gio, glib};

use super::HarvestWindow;
#[cfg(debug_assertions)]
use super::job::slow;
use super::notifying::Of;
use crate::db::{self, Database, ImportListing, file_name};
use crate::deletion::gate::Gate;
use crate::deletion::look::{self, Look};
use crate::deletion::{self, Event, OpenCard, Outcome, RealSteps, Refused, Steps, Task, Why};
use crate::immich::keyring;
use crate::import::unix_now;
use crate::sources;
use crate::ui::count;
use crate::ui::gate_card::{GateFacts, Stopped, done_text, notification, stay_text};

/// The gates and the deletions of a window.
#[derive(Default)]
pub(crate) struct Deleting {
    /// The one under way.
    run: RefCell<Option<Run>>,
    /// Why the last deletion of an import stopped.
    stopped: RefCell<HashMap<i64, Stopped>>,
    /// What is known of the imports shown.
    known: RefCell<HashMap<i64, Known>>,
    /// The number of the last look at the imports shown: what an earlier
    /// one found is out of date.
    turn: Cell<u64>,
    /// The gates of the last look that are not known yet.
    looking: Cell<usize>,
    /// Another look was asked for meanwhile, and waits for them.
    look_again: Cell<bool>,
    /// What deletions that were broken off left is being settled.
    settling: Cell<bool>,
    /// Settling was asked for while a deletion, another settling or a rename
    /// was under way: it is done once that is over.
    settle_again: Cell<bool>,
}

struct Run {
    import: i64,
    stop: Arc<AtomicBool>,
    /// So many of so many files were looked at.
    progress: (usize, usize),
    /// The window closes when it has stopped.
    close_after: bool,
}

impl Drop for Run {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

#[derive(Clone, Debug)]
struct Known {
    look: Look,
    card: String,
    destination: PathBuf,
}

impl Known {
    fn shown_destination(&self) -> String {
        sources::display_path(&self.destination, &glib::home_dir())
    }
}

/// The steps of a deletion as they are; in a debug build as slow as a test
/// asks for, so that its state can be seen.
struct WindowSteps;

impl Steps for WindowSteps {
    #[cfg(debug_assertions)]
    fn sum_of_copy(&self, copy: &Path, buffer: &mut [u8]) -> std::io::Result<(String, u64)> {
        slow::wait();
        RealSteps.sum_of_copy(copy, buffer)
    }
}

impl HarvestWindow {
    pub(super) fn setup_deleting(&self) {
        // The copies may have moved meanwhile, or a disk come back.
        self.connect_is_active_notify(|window| {
            if window.is_active() {
                window.show_gates();
            }
        });
        self.settings().connect_changed(
            Some("delete-after-upload"),
            glib::clone!(
                #[weak(rename_to = window)]
                self,
                move |_, _| window.show_gates()
            ),
        );
    }

    /// “Delete Only After the Upload to Immich” (D28).
    pub(super) fn deletes_after_upload(&self) -> bool {
        self.settings().boolean("delete-after-upload")
    }

    /// Files are being deleted from a card.
    pub(super) fn deletion_is_running(&self) -> bool {
        self.imp().deleting.run.borrow().is_some()
    }

    /// What deletions broken off left is being settled.
    pub(super) fn settles(&self) -> bool {
        self.imp().deleting.settling.get()
    }

    /// Something is deleted, or what was is settled.
    pub(super) fn deletes_or_settles(&self) -> bool {
        self.deletion_is_running() || self.settles()
    }

    /// Looks at the gates again once what is being looked at is known: files
    /// uploaded one after another would put the answer off for ever.
    pub(super) fn show_gates_in_turn(&self) {
        let deleting = &self.imp().deleting;
        if deleting.looking.get() > 0 {
            deleting.look_again.set(true);
        } else {
            self.show_gates();
        }
    }

    /// Looks at the gates of the import on the summary and of the one whose
    /// details the Log shows, on another thread, and shows them.
    pub(super) fn show_gates(&self) {
        let deleting = &self.imp().deleting;
        let turn = deleting.turn.get() + 1;
        deleting.turn.set(turn);
        // Also the import whose card goes by itself once its gate is known.
        let mut imports: Vec<i64> = (self.summary_import().into_iter())
            .chain(self.import_in_log())
            .chain(self.ejects_after())
            .collect();
        imports.sort_unstable();
        imports.dedup();
        let (phones, listings): (Vec<ImportListing>, Vec<ImportListing>) = (imports.into_iter())
            .filter_map(|import| self.listed_import(import))
            .filter(|listing| listing.card)
            .partition(ImportListing::is_phone);
        for listing in phones {
            let source = self.source_of(&listing);
            // After what shows the end of the import, as a gate would be.
            glib::spawn_future_local(glib::clone!(
                #[weak(rename_to = window)]
                self,
                async move { window.eject_without_gate(listing.id, source) }
            ));
        }
        deleting.looking.set(listings.len());
        deleting.look_again.set(false);
        for listing in listings {
            let source = self.source_of(&listing);
            let card = source.as_ref().map(|source| source.path.clone());
            let server = self.immich_server().map(|s| s.as_str().to_owned());
            let after_upload = self.deletes_after_upload();
            let window = self.downgrade();
            #[cfg(debug_assertions)]
            let working = self.working("looking at a gate");
            glib::spawn_future_local(async move {
                #[cfg(debug_assertions)]
                let _working = working;
                let import = listing.id;
                let looked = gio::spawn_blocking(move || {
                    let database = Database::open(&db::default_path())?;
                    let card = card.as_deref();
                    look::look(&database, import, card, after_upload, server.as_deref())
                })
                .await;
                let Some(window) = window.upgrade() else {
                    return;
                };
                if window.imp().deleting.turn.get() != turn {
                    return;
                }
                let look = match looked {
                    Ok(Ok(look)) => look,
                    Ok(Err(e)) => {
                        glib::g_warning!("harvest", "cannot read the gate: {e}");
                        None
                    }
                    Err(_) => None,
                };
                let gate = look.as_ref().map(|look| look.gate.clone());
                let known = look.map(|look| Known {
                    look,
                    card: listing.source_label.clone(),
                    destination: PathBuf::from(&listing.destination),
                });
                let mut all = window.imp().deleting.known.borrow_mut();
                match known {
                    Some(known) => drop(all.insert(import, known)),
                    None => drop(all.remove(&import)),
                }
                drop(all);
                window.show_gate(import);
                window.eject_once_known(import, gate.as_ref(), source);
                let deleting = &window.imp().deleting;
                // Ejecting may have begun another look.
                if deleting.turn.get() == turn {
                    deleting.looking.set(deleting.looking.get() - 1);
                    if deleting.looking.get() == 0 && deleting.look_again.get() {
                        window.show_gates();
                    }
                }
            });
        }
    }

    /// The gate of `import` is on the summary or on the details in the Log.
    fn shows_gate_of(&self, import: i64) -> bool {
        self.summary_import() == Some(import) || self.import_in_log() == Some(import)
    }

    /// The import whose details the Log shows.
    fn import_in_log(&self) -> Option<i64> {
        self.imp().journal_shown.borrow().as_ref().map(|i| i.id)
    }

    /// Shows the gates as they are known, without another look at the copies.
    pub(super) fn show_known_gates(&self) {
        let shown = self.summary_import().into_iter();
        for import in shown.chain(self.import_in_log()) {
            self.show_gate(import);
        }
    }

    /// Shows what is known of the gate of `import` where it is shown.
    pub(super) fn show_gate(&self, import: i64) {
        let facts = self.gate_facts(import);
        if self.summary_import() == Some(import) {
            self.imp().summary_page.show_gate(facts.as_ref());
        }
        if self.import_in_log() == Some(import) {
            self.imp().journal_summary.show_gate(facts.as_ref());
        }
    }

    fn gate_facts(&self, import: i64) -> Option<GateFacts> {
        let deleting = &self.imp().deleting;
        let known = deleting.known.borrow().get(&import).cloned()?;
        let run = deleting.run.borrow();
        let running = run.as_ref().filter(|run| run.import == import);
        let waits_for = if self.files_are_renamed() {
            Some(gettext("Files are being renamed"))
        } else if run.is_some() || deleting.settling.get() || self.import_is_running() {
            Some(gettext(
                "Wait until the import or the deletion under way ends",
            ))
        } else {
            None
        };
        Some(GateFacts {
            running: running.map(|run| run.progress),
            waits_for,
            stopped: deleting.stopped.borrow().get(&import).cloned(),
            destination: known.shown_destination(),
            card: known.card,
            look: known.look,
        })
    }

    /// “Delete 140 Files From the Card”: asks, with “Cancel” as the default.
    pub(super) fn ask_to_delete(&self, import: i64) {
        #[cfg(debug_assertions)]
        if crate::application::debug::card_trial() {
            eprintln!("harvest: trial: the deletion from the card is refused");
            return;
        }
        if self.deletion_is_running() || self.import_is_running() {
            return;
        }
        let Some(known) = self.imp().deleting.known.borrow().get(&import).cloned() else {
            return;
        };
        let Some(question) = question(&known) else {
            return;
        };
        let dialog = adw::AlertDialog::new(Some(&question.heading), Some(&question.body));
        if !question.notes.is_empty() {
            let notes = gtk::Label::builder()
                .label(question.notes.join("\n"))
                .wrap(true)
                .justify(gtk::Justification::Center)
                .css_classes(["dimmed"])
                .build();
            dialog.set_extra_child(Some(&notes));
        }
        dialog.add_response("cancel", &gettext("_Cancel"));
        dialog.add_response("delete", &gettext("_Delete From the Card"));
        dialog.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
        dialog.set_default_response(Some("cancel"));
        dialog.set_close_response("cancel");
        dialog.connect_response(
            Some("delete"),
            glib::clone!(
                #[weak(rename_to = window)]
                self,
                move |_, _| {
                    window.delete_from_card(import);
                    window.focus_gate();
                }
            ),
        );
        // It gives the focus back once it is gone, which may be later.
        dialog.connect_closed(glib::clone!(
            #[weak(rename_to = window)]
            self,
            move |_| window.focus_gate()
        ));
        dialog.present(Some(self));
    }

    /// The button that had the keyboard focus is not there while files are
    /// deleted: “Cancel” gets it.
    fn focus_gate(&self) {
        let imp = self.imp();
        for summary in [&imp.summary_page, &imp.journal_summary] {
            if self.deletion_is_running() && summary.is_mapped() {
                summary.focus_gate();
            }
        }
    }

    /// Deletes the files of `import` from its card, which is asked for and
    /// checked again by the engine.
    fn delete_from_card(&self, import: i64) {
        #[cfg(debug_assertions)]
        if crate::application::debug::card_trial() {
            eprintln!("harvest: trial: the deletion from the card is refused");
            return;
        }
        let deleting = &self.imp().deleting;
        if deleting.run.borrow().is_some()
            || deleting.settling.get()
            || self.import_is_running()
            || self.waits_for_rename()
        {
            return;
        }
        let source = self
            .listed_import(import)
            .and_then(|listing| self.source_of(&listing));
        let Some(card) = source.map(|source| source.path) else {
            self.show_gates();
            return;
        };
        #[cfg(debug_assertions)]
        slow::from_env();
        deleting.stopped.borrow_mut().remove(&import);
        let files = match deleting.known.borrow().get(&import).map(|k| &k.look.gate) {
            Some(Gate::Open { files, stay, .. }) => files + stay,
            _ => 0,
        };
        let stop = Arc::new(AtomicBool::new(false));
        deleting.run.replace(Some(Run {
            import,
            stop: stop.clone(),
            progress: (0, files),
            close_after: false,
        }));
        // Its thumbnails wait: the card does one thing at a time.
        if let Some(loader) = self.imp().thumbnails.get() {
            loader.prefetch(Vec::new());
        }
        self.update_import_actions();
        self.show_gate(import);
        let server = self.immich_server();
        // Asked about the files first, when they may go only after their
        // upload (D87).
        let asked = server.clone().filter(|_| self.deletes_after_upload());
        let mut task = Task {
            import,
            card: card.clone(),
            after_upload: None,
            server: server.map(|s| s.as_str().to_owned()),
        };
        // Weak, so that a deletion does not keep the window.
        let window = self.downgrade();
        #[cfg(debug_assertions)]
        let working = self.working("deleting from a card");
        glib::spawn_future_local(async move {
            #[cfg(debug_assertions)]
            let _working = working;
            if let Some(server) = asked {
                let key = match keyring::load(&server).await {
                    Ok(Some(key)) => Ok(key),
                    Ok(None) => Err(Stopped::NoKey),
                    Err(e) => Err(Stopped::Keyring(e)),
                };
                match key {
                    Ok(key) => task.after_upload = Some((server, key)),
                    Err(stopped) => {
                        if let Some(window) = window.upgrade() {
                            window.deletion_not_started(import, &card, stopped);
                        }
                        return;
                    }
                }
            }
            let events = deletion::start(WindowSteps, task, db::default_path(), stop);
            while let Ok(event) = events.recv().await {
                let Some(window) = window.upgrade() else {
                    break;
                };
                match event {
                    Event::Progress(done, of) => {
                        if let Some(run) = window.imp().deleting.run.borrow_mut().as_mut() {
                            run.progress = (done, of);
                        }
                        window.show_gate(import);
                    }
                    Event::Over(result) => window.deletion_over(import, &card, &result),
                }
            }
        });
    }

    fn deletion_over(&self, import: i64, card: &Path, result: &Result<Outcome, Refused>) {
        let (stopped, gone) = match result {
            Ok(outcome) => {
                glib::g_message!(
                    "harvest",
                    "deletion from the card: {} deleted, {} gone, {} left, {:?}",
                    outcome.deleted,
                    outcome.gone,
                    outcome.left.len(),
                    outcome.stopped
                );
                (
                    outcome.stopped.as_ref().and_then(Stopped::of),
                    outcome.deleted + outcome.gone,
                )
            }
            Err(refused) => {
                let stopped = match refused {
                    // It says why, looked at again.
                    Refused::Gate(gate) => {
                        glib::g_message!("harvest", "nothing to delete from the card: {gate:?}");
                        None
                    }
                    Refused::NotACard => None,
                    Refused::Card(e) => Some(Stopped::Card(e.to_string())),
                    Refused::Server(e) => {
                        glib::g_message!("harvest", "nothing deleted, Immich: {e}");
                        Some(Stopped::Server(e.clone()))
                    }
                    Refused::Database(e) => Some(Stopped::Database(e.to_string())),
                };
                (stopped, 0)
            }
        };
        let changed = match result {
            Ok(Outcome {
                stopped: Some(Why::CopyChanged(copy)),
                ..
            }) => Some(file_name(&copy.to_string_lossy()).to_owned()),
            _ => None,
        };
        let ended = matches!(result, Ok(outcome) if outcome.stopped.is_none());
        self.deletion_told(import, card, stopped, gone, changed.as_deref(), ended);
    }

    /// The deletion of the files of `import` did not start, as the server
    /// could not be asked about them.
    fn deletion_not_started(&self, import: i64, card: &Path, stopped: Stopped) {
        glib::g_message!("harvest", "nothing deleted, no key of Immich: {stopped:?}");
        self.deletion_told(import, card, Some(stopped), 0, None, false);
    }

    /// Says how a deletion went: why it `stopped`, how many files are `gone`
    /// from `card`, the copy that `changed`, and whether it `ended` with
    /// nothing in its way.
    fn deletion_told(
        &self,
        import: i64,
        card: &Path,
        stopped: Option<Stopped>,
        gone: usize,
        changed: Option<&str>,
        ended: bool,
    ) {
        let deleting = &self.imp().deleting;
        let close = deleting.run.take().is_some_and(|run| run.close_after);
        let name = (deleting.known.borrow().get(&import)).map(|known| known.card.clone());
        let name = name.unwrap_or_default();
        if gone > 0 || stopped.is_some() || changed.is_some() {
            let (title, body) = notification(gone, &name, stopped.as_ref(), changed);
            self.tell(Of::Deletion(import), &title, body.as_deref());
        }
        if let Some(stopped) = stopped {
            deleting.stopped.borrow_mut().insert(import, stopped);
        }
        self.update_import_actions();
        if close {
            self.close();
            return;
        }
        if ended && gone > 0 {
            self.toast(&done_text(gone, &name));
        }
        // Once its gate is looked at again.
        if ended && gone > 0 && self.shows_gate_of(import) {
            self.eject_after_deletion(import);
        }
        self.card_changed(card);
        self.show_gates();
        // What is not on the server any more is among what was not uploaded.
        self.show_uploads();
        self.imp().summary_page.leave_gate();
        self.imp().journal_summary.leave_gate();
        self.settle_if_asked();
        self.cards_after_deletion(ended);
    }

    /// “Cancel”: the deletion ends with the file under way.
    pub(super) fn stop_deleting(&self) {
        if let Some(run) = self.imp().deleting.run.borrow().as_ref() {
            run.stop.store(true, Ordering::Relaxed);
        }
        self.action_set_enabled("win.stop-deleting", false);
    }

    /// Before the window closes: a deletion ends with the file under way,
    /// and the window closes then. `true` when it is to stay for now.
    pub(super) fn stops_deletion_before_closing(&self) -> bool {
        let running = match self.imp().deleting.run.borrow_mut().as_mut() {
            Some(run) => {
                run.close_after = true;
                true
            }
            None => false,
        };
        if running {
            self.stop_deleting();
        }
        running
    }

    /// Writes down what the deletions that were broken off took from the
    /// cards that are in the reader now (D57). Nothing is deleted. While a
    /// deletion, another settling or a rename is under way, it waits for that
    /// to end: a card inserted meanwhile is settled then. It looks for the
    /// copies by the names the database has, which a rename changes at its end.
    pub(super) fn settle_deletions(&self) {
        let deleting = &self.imp().deleting;
        if self.deletes_or_settles() || self.files_are_renamed() {
            deleting.settle_again.set(true);
            return;
        }
        let Some(broken_off) =
            self.read_database("the deletions broken off", |db| db.deletions_broken_off())
        else {
            return;
        };
        let cards: Vec<(i64, PathBuf)> = (broken_off.into_iter())
            .filter_map(|import| {
                let listing = self.listed_import(import)?;
                Some((import, self.source_of(&listing)?.path))
            })
            .collect();
        if cards.is_empty() {
            return;
        }
        deleting.settling.set(true);
        self.update_eject();
        self.update_rename_lock();
        let window = self.downgrade();
        #[cfg(debug_assertions)]
        let working = self.working("settling deletions broken off");
        glib::spawn_future_local(async move {
            #[cfg(debug_assertions)]
            let _working = working;
            let settled = gio::spawn_blocking(move || {
                let settled = settle(&cards);
                #[cfg(debug_assertions)]
                slow::wait_while_held();
                settled
            })
            .await;
            match settled {
                Ok(Ok(files)) => {
                    glib::g_message!("harvest", "{files} files deleted before are written down")
                }
                Ok(Err(e)) => glib::g_warning!("harvest", "cannot settle a deletion: {e}"),
                Err(_) => glib::g_warning!("harvest", "a deletion was not settled"),
            }
            if let Some(window) = window.upgrade() {
                window.imp().deleting.settling.set(false);
                window.update_eject();
                window.update_rename_lock();
                window.show_gates();
                window.settle_if_asked();
                window.import_next();
            }
        });
    }

    /// Settles what was asked for while a deletion, another settling or a
    /// rename was under way.
    pub(super) fn settle_if_asked(&self) {
        if self.imp().deleting.settle_again.take() {
            self.settle_deletions();
        }
    }
}

fn settle(cards: &[(i64, PathBuf)]) -> Result<usize, db::DbError> {
    let database = Database::open(&db::default_path())?;
    let mut files = 0;
    for (import, path) in cards {
        // One that is away again is settled another time.
        if let Ok(card) = OpenCard::open(path) {
            files += deletion::settle(&database, &RealSteps, *import, &card, unix_now)?;
        }
    }
    Ok(files)
}

/// What is asked before a deletion.
#[derive(Debug, PartialEq, Eq)]
struct Question {
    heading: String,
    body: String,
    /// What else there is to know, a line each.
    notes: Vec<String>,
}

/// The question before the files of an import are deleted, when they can be.
fn question(known: &Known) -> Option<Question> {
    let Gate::Open {
        files, bytes, stay, ..
    } = known.look.gate
    else {
        return None;
    };
    let heading = ngettext(
        "Delete {n} File From Card {card}?",
        "Delete {n} Files From Card {card}?",
        count(files),
    )
    .replace("{n}", &files.to_string())
    .replace("{card}", &known.card);
    // Translators: {size} is the size of the photos and videos, {path} the
    // destination folder.
    let body = gettext(
        "{size} of photos and videos from this import will be gone from the card. Their copies are in {path} and were verified. This cannot be undone.",
    )
    .replace("{size}", &glib::format_size(bytes))
    .replace("{path}", &whole_at_its_start(&known.shown_destination()));
    let mut notes = Vec::new();
    let raw = known.look.raw_left;
    if raw > 0 {
        let text = ngettext(
            "{n} RAW file will stay on the card.",
            "{n} RAW files will stay on the card.",
            count(raw),
        );
        notes.push(text.replace("{n}", &raw.to_string()));
    }
    if stay > 0 {
        notes.push(format!("{}.", stay_text(stay)));
    }
    let not_uploaded = known.look.not_uploaded;
    if not_uploaded > 0 {
        let text = ngettext(
            "{n} file was not uploaded to Immich.",
            "{n} files were not uploaded to Immich.",
            count(not_uploaded),
        );
        notes.push(text.replace("{n}", &not_uploaded.to_string()));
    }
    Some(Question {
        heading,
        body,
        notes,
    })
}

/// `path` for a text that wraps: a word joiner after its first slash, so
/// that no line ends between `~/`, or the slash of the root, and the folder
/// after it. The other slashes get none: a long path wraps after them, and
/// would otherwise be cut inside a name, with a hyphen it does not have.
fn whole_at_its_start(path: &str) -> String {
    path.replacen('/', "/\u{2060}", 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn known(gate: Gate) -> Known {
        Known {
            look: Look {
                import: 1,
                gate,
                files: 140,
                deleted: 0,
                changed: None,
                raw_left: 0,
                not_uploaded: 0,
                deleted_at: None,
            },
            card: "LUMIX".to_owned(),
            destination: PathBuf::from("/mnt/photos"),
        }
    }

    fn open(stay: usize) -> Gate {
        Gate::Open {
            files: 140,
            bytes: 16_100_000_000,
            deleted: 0,
            stay,
        }
    }

    #[test]
    fn the_question_tells_the_files_their_size_and_their_copies() {
        let question = question(&known(open(0))).unwrap();
        assert_eq!(question.heading, "Delete 140 Files From Card LUMIX?");
        assert_eq!(
            question.body,
            "16.1\u{a0}GB of photos and videos from this import will be gone from the card. \
             Their copies are in /\u{2060}mnt/photos and were verified. This cannot be undone."
        );
        assert!(question.notes.is_empty());
    }

    /// The path of the copies as the question shows it.
    fn shown_path(destination: &Path) -> String {
        let mut known = known(open(0));
        known.destination = destination.to_owned();
        let body = question(&known).unwrap().body;
        let (_, rest) = body.split_once("Their copies are in ").unwrap();
        rest.split_once(" and were verified").unwrap().0.to_owned()
    }

    /// No line of the question ends after the first slash of the path: a
    /// word joiner keeps `~/`, or the slash of the root, with the folder
    /// after it. The other slashes get none, and a long path wraps after
    /// them.
    #[test]
    fn the_first_slash_of_the_path_stays_with_the_folder_after_it() {
        let home = glib::home_dir();
        assert_eq!(shown_path(&home.join("Pictures")), "~/\u{2060}Pictures");
        assert_eq!(
            shown_path(&home.join("Photos/2026/Sea")),
            "~/\u{2060}Photos/2026/Sea"
        );
        assert_eq!(shown_path(Path::new("/mnt/photos")), "/\u{2060}mnt/photos");
        assert_eq!(shown_path(&home), "~");
    }

    #[test]
    fn the_question_tells_what_stays_and_what_was_not_uploaded() {
        let mut known = known(open(1));
        known.look.raw_left = 12;
        known.look.not_uploaded = 140;
        assert_eq!(
            question(&known).unwrap().notes,
            [
                "12 RAW files will stay on the card.",
                "1 file changed and will stay on the card.",
                "140 files were not uploaded to Immich."
            ]
        );
    }

    #[test]
    fn nothing_is_asked_with_the_gate_closed() {
        assert_eq!(question(&known(Gate::Closed(Vec::new()))), None);
        let done = Gate::Done {
            deleted: 140,
            stay: 0,
        };
        assert_eq!(question(&known(done)), None);
    }
}
