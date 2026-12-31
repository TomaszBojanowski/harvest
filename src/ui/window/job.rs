// SPDX-License-Identifier: GPL-3.0-or-later

//! An import in the window (PLAN.md 4.5, D38): it starts from the panel,
//! runs on its own thread and takes over the Import view of its source,
//! with the screen of progress and then the summary. The other sources can
//! be looked at meanwhile, and their thumbnails go on; those of its own
//! source wait until it is done.
//!
//! An import left with files to copy is offered again when its card or
//! folder is shown, after comparing its plan with what is there (D40).

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::{gettext, ngettext};
use gtk::{gio, glib};

use super::HarvestWindow;
use super::content::key_of;
use super::journal::absent_text;
use super::notifying::Of;
use super::shot_list::ShotList;
use crate::copy::{Fs, RealFs};
use crate::db::{self, Database, DbError, Unfinished};
use crate::import::{
    self, CannotAbandon, CompareError, Comparison, Event, Outcome, Refused, Request, Resume,
    ShotRequest, SourceFacts,
};
use crate::pattern::PatternError;
use crate::sources::{self, Source};
use crate::ui::import_summary::{self, SummaryDetails, SummaryFacts};
use crate::ui::{cannot_write_text, count, system_said, time_text};

/// An import shown in the window.
pub(crate) struct Job {
    /// The folder of its source.
    source: PathBuf,
    label: String,
    /// Its source is a card, not a folder.
    card: bool,
    /// Its source is the files of an iPhone (D96).
    phone: bool,
    /// Where the copies go.
    destination: PathBuf,
    stop: Arc<AtomicBool>,
    /// The system said its card was removed.
    removed: Arc<AtomicBool>,
    started: Instant,
    /// It has passed its checks and shows its screens.
    shown: bool,
    /// Still copying.
    running: bool,
    /// The title of the window once it is over, as its summary says.
    ended: String,
    /// The window closes when it has stopped (D38).
    close_after: bool,
    /// Gone on with from the Log: its source is shown once it runs.
    from_log: bool,
    /// Its number in the database, once it is over.
    import: Option<i64>,
    /// Its card is ejected after it, when nothing is in the way (D58).
    eject: bool,
    /// It started by itself (D59).
    by_itself: bool,
    /// Once it is over: nothing went wrong.
    clean: bool,
}

/// What the user asked for before an import is compared with its source.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Asked {
    /// Nothing: the program offers to finish it.
    No,
    ToFinish,
    ToTryAgain,
}

/// How an import of the window reads and writes: as the system does, told
/// by the window when its card is removed (D43).
pub(super) struct JobFs {
    removed: Arc<AtomicBool>,
}

impl Fs for JobFs {
    #[cfg(debug_assertions)]
    fn read_source(&self, source: &mut std::fs::File, buffer: &mut [u8]) -> std::io::Result<usize> {
        slow::wait();
        if slow::fails() {
            return Err(std::io::Error::from_raw_os_error(libc::EIO));
        }
        RealFs.read_source(source, buffer)
    }

    fn source_removed(&self) -> bool {
        self.removed.load(Ordering::Relaxed)
    }
}

/// In a debug build a test can make an import read slowly, hold an import or
/// a deletion between its reads, make reads fail, and hold the settling of
/// deletions broken off, so that it can act while they are under way.
#[cfg(debug_assertions)]
pub(super) mod slow {
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::time::Duration;

    /// Milliseconds to wait at each read of a card.
    pub(crate) static DELAY_MS: AtomicU64 = AtomicU64::new(0);
    /// The next reads of a card that fail, as many as a test asks for.
    pub(crate) static FAILING: AtomicU64 = AtomicU64::new(0);
    /// The reads of a card that may go before the next one waits for a test
    /// to let it, which holds an import under way; any number at `u64::MAX`.
    pub(crate) static LEFT: AtomicU64 = AtomicU64::new(u64::MAX);
    /// While set, the settling of deletions broken off waits once it has
    /// written them down, so that a test can act while it is under way.
    pub(crate) static SETTLING_HELD: AtomicBool = AtomicBool::new(false);

    pub(crate) fn fails() -> bool {
        // One thread reads a card.
        let left = FAILING.load(Ordering::Relaxed);
        FAILING.store(left.saturating_sub(1), Ordering::Relaxed);
        left > 0
    }

    pub(crate) fn wait() {
        loop {
            match LEFT.load(Ordering::Relaxed) {
                u64::MAX => break,
                0 => std::thread::sleep(Duration::from_millis(10)),
                left => {
                    let taken =
                        LEFT.compare_exchange(left, left - 1, Ordering::Relaxed, Ordering::Relaxed);
                    if taken.is_ok() {
                        break;
                    }
                }
            }
        }
        let delay = DELAY_MS.load(Ordering::Relaxed);
        if delay > 0 {
            std::thread::sleep(Duration::from_millis(delay));
        }
    }

    /// Waits while [`SETTLING_HELD`] is set.
    pub(crate) fn wait_while_held() {
        while SETTLING_HELD.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// `HARVEST_DEBUG_IMPORT_DELAY=25`: the milliseconds of [`DELAY_MS`].
    pub(crate) fn from_env() {
        if let Some(delay) = std::env::var("HARVEST_DEBUG_IMPORT_DELAY")
            .ok()
            .and_then(|d| d.parse().ok())
        {
            DELAY_MS.store(delay, Ordering::Relaxed);
        }
    }
}

impl HarvestWindow {
    /// The source at `position` is the one being imported.
    pub(super) fn is_import_source(&self, position: usize) -> bool {
        let imp = self.imp();
        let sources = imp.sources.borrow();
        imp.job
            .borrow()
            .as_ref()
            .is_some_and(|job| sources[position].source.path == job.source)
    }

    /// Where the import under way copies to.
    pub(super) fn import_destination(&self) -> Option<PathBuf> {
        let job = self.imp().job.borrow();
        job.as_ref()
            .filter(|job| job.running)
            .map(|job| job.destination.clone())
    }

    /// An import is copying.
    pub(super) fn import_is_running(&self) -> bool {
        self.imp()
            .job
            .borrow()
            .as_ref()
            .is_some_and(|job| job.running)
    }

    /// The import of the new shots of `source`, with the latest settings
    /// and without names of sessions.
    pub(super) fn start_import_of(&self, source: &Source, list: &ShotList) {
        let settings = self.settings();
        let request = Request {
            pattern: settings.string("path-pattern").into(),
            upload: self.upload_target_of_settings(),
            ..self.request_of(source, list, |_| String::new())
        };
        let (stop, fs) = self.begin_job(
            source.path.clone(),
            source.name.clone(),
            (source.is_card(), source.is_phone()),
            request.destination.clone(),
            settings.boolean("eject-after-import"),
        );
        if let Some(job) = self.imp().job.borrow_mut().as_mut() {
            job.by_itself = true;
            // Behind the Log too: the window stays at its view (D77).
            job.from_log = false;
        }
        self.follow(import::start(fs, request, db::default_path(), stop));
    }

    /// The import of the panel: checked and planned on its own thread.
    pub(super) fn start_import(&self) {
        if self.imp().job.borrow().is_some() {
            return;
        }
        if self.deletion_is_running() {
            self.toast(&gettext("Files are being deleted from a card"));
            return;
        }
        if self.waits_for_rename() {
            return;
        }
        let Some((request, label)) = self.import_request() else {
            return;
        };
        let card = request.source.kind == "card";
        let phone = (request.source.uuid.as_deref()).is_some_and(crate::phone::is_udid);
        let (stop, fs) = self.begin_job(
            request.source.path.clone(),
            label,
            (card, phone),
            request.destination.clone(),
            self.import_panel().ejects(),
        );
        self.follow(import::start(fs, request, db::default_path(), stop));
    }

    /// While files are renamed no import starts (D110), which a toast says.
    fn waits_for_rename(&self) -> bool {
        let renaming = self.files_are_renamed();
        if renaming {
            self.toast(&gettext("Files are being renamed"));
        }
        renaming
    }

    /// Notes a new import of the source at `source`, a card and the files
    /// of an iPhone or not.
    fn begin_job(
        &self,
        source: PathBuf,
        label: String,
        (card, phone): (bool, bool),
        destination: PathBuf,
        eject: bool,
    ) -> (Arc<AtomicBool>, JobFs) {
        #[cfg(debug_assertions)]
        slow::from_env();
        let stop = Arc::new(AtomicBool::new(false));
        let removed = Arc::new(AtomicBool::new(false));
        self.imp().job.replace(Some(Job {
            source,
            label,
            card,
            phone,
            destination,
            stop: stop.clone(),
            removed: removed.clone(),
            started: Instant::now(),
            shown: false,
            running: true,
            ended: String::new(),
            close_after: false,
            from_log: self.shows_view("log"),
            import: None,
            eject,
            by_itself: false,
            clean: false,
        }));
        self.update_import_actions();
        (stop, JobFs { removed })
    }

    /// The folder the import of the window is from, and whether that is
    /// a card.
    pub(super) fn job_source(&self) -> Option<(PathBuf, bool)> {
        let job = self.imp().job.borrow();
        job.as_ref().map(|job| (job.source.clone(), job.card))
    }

    /// The card of `import`, the one of the window, is ejected after it;
    /// none for another import.
    pub(super) fn job_ejects(&self, import: i64) -> Option<bool> {
        let job = self.imp().job.borrow();
        job.as_ref()
            .filter(|job| job.import == Some(import))
            .map(|job| job.eject)
    }

    /// Where the copies of the import of the window go.
    pub(super) fn job_destination(&self) -> Option<PathBuf> {
        let job = self.imp().job.borrow();
        job.as_ref().map(|job| job.destination.clone())
    }

    /// The card at `path` was removed: the import of it, if one runs, is
    /// told (D43).
    pub(super) fn note_source_removed(&self, path: &std::path::Path) {
        if let Some(job) = self.imp().job.borrow().as_ref()
            && job.running
            && job.source == path
        {
            job.removed.store(true, Ordering::Relaxed);
        }
    }

    /// Hands the events of a job to the window as they come.
    fn follow(&self, events: async_channel::Receiver<Event>) {
        let window = self.downgrade();
        #[cfg(debug_assertions)]
        let working = self.working("importing");
        glib::spawn_future_local(async move {
            #[cfg(debug_assertions)]
            let _working = working;
            while let Ok(event) = events.recv().await {
                let Some(window) = window.upgrade() else {
                    break;
                };
                window.import_event(event);
            }
        });
    }

    /// The selected shots of the source shown, with the names of their
    /// sessions from the panel.
    fn import_request(&self) -> Option<(Request, String)> {
        let list = self.shown_list()?;
        let source = self.shown_source()?;
        let panel = self.import_panel();
        let request = self.request_of(&source, &list, |key| panel.session_name(key));
        Some((request, source.name))
    }

    /// The selected shots of `list`, of `source`, with the names of their
    /// sessions by the path of the first file of each.
    fn request_of(
        &self,
        source: &Source,
        list: &ShotList,
        name_of: impl Fn(&str) -> String,
    ) -> Request {
        let selection = list.selection();
        let shots = list.shots();
        let panel = self.import_panel();
        let mut requested = Vec::new();
        for session in 0..list.session_count() {
            let Some(range) = list.session_range(session) else {
                continue;
            };
            let name = name_of(&shots[range.start].main.path.to_string_lossy());
            for i in range.filter(|i| selection.is_selected(*i)) {
                let shot = &shots[i];
                requested.push(ShotRequest {
                    files: shot.files().cloned().collect(),
                    session: name.clone(),
                });
            }
        }
        Request {
            source: SourceFacts {
                kind: if source.is_card() { "card" } else { "folder" },
                label: source.name.clone(),
                uuid: source.uuid(),
                path: source.path.clone(),
            },
            destination: self.destination(),
            pattern: panel.pattern_text(),
            video_pattern: panel.video_pattern_text(),
            shots: requested,
            digits: panel.counter_digits(),
            photos: gettext("Photos"),
            videos: gettext("Videos"),
            template: panel.template(),
            upload: self.upload_target(),
        }
    }

    /// The folder of the source shown (debug builds, for the tour).
    #[cfg(debug_assertions)]
    pub(super) fn shown_source_path(&self) -> Option<PathBuf> {
        self.shown_source().map(|source| source.path)
    }

    pub(super) fn shown_source(&self) -> Option<Source> {
        let imp = self.imp();
        let current = imp.current.borrow();
        imp.sources
            .borrow()
            .iter()
            .find(|e| Some(&e.item) == current.as_ref())
            .map(|e| e.source.clone())
    }

    pub(super) fn import_event(&self, event: Event) {
        let imp = self.imp();
        match event {
            Event::Refused(refused) => {
                let job = imp.job.take();
                self.update_import_actions();
                match job.filter(|job| job.by_itself) {
                    Some(job) => self.auto_import_refused(&job.source, &refused),
                    None => self
                        .show_alert(&gettext("Cannot Start the Import"), &refused_text(&refused)),
                }
                self.update_content();
                // No import after all: a card that waited for it has its turn.
                self.import_next();
            }
            Event::Failed(error) => {
                glib::g_warning!("harvest", "the import failed: {error}");
                imp.job.take();
                self.update_import_actions();
                let why = match &error {
                    DbError::TooNew { .. } => super::journal::cannot_read_text(&error),
                    _ => cannot_write_text(&error),
                };
                self.show_alert(&gettext("The Import Failed"), &why);
                self.update_content();
                self.import_next();
            }
            Event::Started { files } => {
                let (source, root) = imp
                    .job
                    .borrow()
                    .as_ref()
                    .map(|job| (job.label.clone(), job.source.clone()))
                    .unwrap_or_default();
                self.forget_refusal(&root);
                let uuid = (imp.sources.borrow().iter())
                    .find(|e| e.source.path == root)
                    .and_then(|e| e.source.uuid());
                let speed = self.earlier_speed(uuid.as_deref());
                imp.progress_page.start(files, speed, &source, root);
                let from_log = imp.job.borrow_mut().as_mut().is_some_and(|job| {
                    job.shown = true;
                    std::mem::take(&mut job.from_log)
                });
                if from_log {
                    self.show_job_source();
                }
                self.close_import();
                // Its thumbnails wait: the card reads one file at a time.
                if let Some(loader) = imp.thumbnails.get() {
                    loader.prefetch(Vec::new());
                }
                self.update_content();
                // Behind another view the focus stays where it is.
                if self.shows_view("import") {
                    imp.progress_page.focus_stop();
                }
            }
            Event::Bytes(read) => imp.progress_page.set_read(read),
            Event::Done { position, copy } => imp.progress_page.file_done(position, copy),
            Event::Error => imp.progress_page.file_failed(),
            Event::Finished { import, outcome } => self.import_finished(import, outcome),
        }
    }

    fn import_finished(&self, import: i64, outcome: Outcome) {
        let imp = self.imp();
        let close = {
            let mut job = imp.job.borrow_mut();
            let Some(job) = job.as_mut() else {
                return;
            };
            job.running = false;
            job.shown = true;
            job.ended = import_summary::window_title(&outcome);
            job.import = Some(import);
            job.clean = outcome.is_clean();
            job.close_after
        };
        if close {
            imp.job.replace(None);
            self.close();
            return;
        }
        let (files, resumed, clocks) = self
            .read_database("the files of the import", |database: &mut Database| {
                Ok((
                    database.files(import)?,
                    database.is_resumed(import)?,
                    database.corrected_clocks(import)?,
                ))
            })
            .unwrap_or_default();
        let (details, source, root, destination, (card, phone), eject) = {
            let job = imp.job.borrow();
            let job = job.as_ref().expect("the job was there above");
            (
                SummaryDetails {
                    time: (!resumed).then(|| time_text(job.started.elapsed().as_secs().max(1))),
                    ..summary_details(&job.label, &job.destination, &files)
                },
                job.label.clone(),
                job.source.clone(),
                job.destination.clone(),
                (job.card, job.phone),
                job.eject,
            )
        };
        // For the cards that wait (D77): only the summary of a card, after
        // an import without problems.
        let makes_way = outcome.is_clean() && card;
        self.eject_after_import(import, &outcome, eject && card);
        let (title, body) = import_summary::notification(&outcome, &source);
        self.tell(Of::Import(import), &title, body.as_deref());
        let told = import_summary::end_announcement(&outcome, &source, (card, phone));
        self.mark_imported(&root, &destination, &files);
        // Its sessions are the latest now.
        imp.recent_names.take();
        // Until it is known.
        imp.summary_page.show_gate(None);
        imp.summary_page.show_facts(&SummaryFacts {
            outcome,
            files,
            details,
            root: root.clone(),
            card,
            phone,
            clocks,
        });
        self.update_import_actions();
        self.show_uploads();
        self.read_destination_space();
        self.refresh_journal();
        self.show_gates();
        self.update_content();
        if imp.source_stack.visible_child_name().as_deref() == Some("summary") {
            imp.summary_page.focus_next();
        }
        imp.summary_page
            .announce(&told, gtk::AccessibleAnnouncementPriority::Medium);
        #[cfg(debug_assertions)]
        imp.announced.borrow_mut().push(told);
        self.cards_after_import(&root, makes_way, import, &source);
    }

    /// The import whose summary is shown.
    pub(super) fn summary_import(&self) -> Option<i64> {
        self.imp().job.borrow().as_ref().and_then(|job| job.import)
    }

    /// The summary makes way for the card that waited for the end of its
    /// import (D77), without "Done" and what that does: it is in the Log.
    pub(super) fn leave_summary_to_cards(&self) {
        self.imp().job.take();
        self.update_import_actions();
    }

    /// Leaves the summary for the shots of the source.
    pub(super) fn close_summary(&self) {
        let imp = self.imp();
        if self.import_is_running() || self.deletion_is_running() {
            return;
        }
        self.forget_ejecting();
        let left = imp.job.take();
        self.update_import_actions();
        self.update_content();
        if let (Some(loader), Some(list)) = (imp.thumbnails.get(), self.shown_list()) {
            loader.prefetch(list.shots().iter().map(|s| key_of(&s.main)).collect());
        }
        // The focus left with "Done".
        self.focus_back_to_shots();
        if let Some(job) = left {
            self.eject_with_done(&job.source, job.eject && job.card, job.clean);
        }
        // A card that waited for the summary to be closed has its turn.
        self.import_next();
    }

    /// Files noted as changed on a card that is in now are looked at again
    /// (D73): those as planned after all come back; then the gates and an
    /// import left unfinished are as they are now.
    pub(super) fn recheck_changed_files(&self) {
        let Some(imports) = self.read_database("the imports with changed files", |db| {
            db.imports_with_changed_files()
        }) else {
            return;
        };
        let cards: Vec<(i64, PathBuf)> = (imports.into_iter())
            .filter_map(|import| {
                let listing = self.listed_import(import)?;
                let source = self.source_of(&listing)?;
                source.is_card().then_some((import, source.path))
            })
            .collect();
        if cards.is_empty() {
            return;
        }
        let window = self.downgrade();
        #[cfg(debug_assertions)]
        let working = self.working("looking at changed files again");
        glib::spawn_future_local(async move {
            #[cfg(debug_assertions)]
            let _working = working;
            let rechecked = gio::spawn_blocking(move || -> Result<usize, DbError> {
                let database = Database::open(&db::default_path())?;
                let mut back = 0;
                for (import, root) in &cards {
                    match import::recheck_changed(&RealFs, &database, *import, root) {
                        Ok(files) => back += files,
                        // Away again: looked at another time.
                        Err(CompareError::Absent) => {}
                        Err(CompareError::Database(e)) => return Err(e),
                    }
                }
                Ok(back)
            })
            .await;
            match rechecked {
                Ok(Ok(0)) => {}
                Ok(Ok(files)) => {
                    glib::g_message!("harvest", "{files} files noted as changed are as planned");
                }
                Ok(Err(e)) => glib::g_warning!("harvest", "cannot look at changed files: {e}"),
                Err(_) => glib::g_warning!("harvest", "changed files were not looked at"),
            }
            if let Some(window) = window.upgrade() {
                window.refresh_journal();
                window.show_gates();
                window.offer_resume();
            }
        });
    }

    /// Offers to finish an import left unfinished from the source shown.
    pub(super) fn offer_resume(&self) {
        if !self.may_offer_resume() {
            return;
        }
        let Some(source) = self.shown_source() else {
            return;
        };
        let Some(unfinished) = self.unfinished_of(&source) else {
            return;
        };
        if self.imp().resume_later.borrow().contains(&unfinished.id) {
            return;
        }
        self.compare_and_go_on(unfinished, source, Asked::No);
    }

    /// A question that the user did not ask for has its place.
    fn may_offer_resume(&self) -> bool {
        !self.import_is_running() && !self.deletion_is_running() && self.visible_dialog().is_none()
    }

    pub(super) fn unfinished_of(&self, source: &Source) -> Option<Unfinished> {
        let kind = if source.is_card() { "card" } else { "folder" };
        let uuid = source.uuid();
        let path = source.path.to_string_lossy();
        self.with_database(|database| {
            database.unfinished_import(kind, uuid.as_deref(), &source.name, &path)
        })?
        .inspect_err(|e| glib::g_warning!("harvest", "cannot read earlier imports: {e}"))
        .ok()
        .flatten()
    }

    /// “Finish the Import” on the summary of a stopped import.
    pub(super) fn resume_shown(&self) {
        let Some((import, kind, label)) = (self.imp().job.borrow().as_ref())
            .and_then(|job| Some((job.import?, (job.card, job.phone), job.label.clone())))
        else {
            return;
        };
        let Some(found) = self.source_to_go_on(import) else {
            return;
        };
        match found {
            (Some(source), Some(unfinished)) => {
                self.compare_and_go_on(unfinished, source, Asked::ToFinish);
            }
            _ => self.toast(&absent_text(kind, &label, false)),
        }
    }

    /// Compares the plan with the source on another thread, then asks. An
    /// import the user asked to finish goes on at once if nothing changed,
    /// one to try again in any case: what changed is left out (D51). With
    /// the card gone meanwhile nothing is noted, and the user asked for it
    /// is told to insert it (D72).
    pub(super) fn compare_and_go_on(&self, unfinished: Unfinished, source: Source, asked: Asked) {
        if asked != Asked::No && self.waits_for_rename() {
            return;
        }
        let root = source.path.clone();
        let window = self.downgrade();
        #[cfg(debug_assertions)]
        let working = self.working("comparing an import with its source");
        glib::spawn_future_local(async move {
            #[cfg(debug_assertions)]
            let _working = working;
            let compared = gio::spawn_blocking(move || {
                let database = Database::open(&db::default_path())?;
                if asked == Asked::ToTryAgain {
                    import::compare_to_try_again(&RealFs, &database, &unfinished, &root)
                } else {
                    import::compare_with_source(&RealFs, &database, &unfinished, &root)
                }
            })
            .await;
            let Some(window) = window.upgrade() else {
                return;
            };
            match compared {
                Ok(Ok(comparison))
                    if asked == Asked::ToTryAgain
                        || (asked == Asked::ToFinish && comparison.changed.is_empty()) =>
                {
                    window.go_on(comparison, &source, Resume::Finish);
                }
                // Something else may have begun during the comparison.
                Ok(Ok(comparison)) => {
                    if asked != Asked::No || window.may_offer_resume() {
                        window.ask_about_resume(comparison, source);
                    }
                }
                Ok(Err(CompareError::Absent)) => {
                    if asked != Asked::No {
                        let try_again = asked == Asked::ToTryAgain;
                        let kind = (source.is_card(), source.is_phone());
                        window.toast(&absent_text(kind, &source.name, try_again));
                    }
                }
                Ok(Err(CompareError::Database(e))) => {
                    glib::g_warning!("harvest", "cannot compare the import: {e}");
                    if asked != Asked::No {
                        window.toast(&super::journal::cannot_read_text(&e));
                    }
                }
                Err(_) => glib::g_warning!("harvest", "the comparison of the import stopped"),
            }
        });
    }

    fn go_on(&self, comparison: Comparison, source: &Source, how: Resume) {
        // A rename may have started during the comparison.
        if self.import_is_running() || self.deletion_is_running() || self.waits_for_rename() {
            return;
        }
        let (stop, fs) = self.begin_job(
            source.path.clone(),
            source.name.clone(),
            (source.is_card(), source.is_phone()),
            comparison.destination.clone(),
            self.settings().boolean("eject-after-import"),
        );
        self.follow(import::resume(
            fs,
            comparison,
            source.path.clone(),
            how,
            db::default_path(),
            stop,
        ));
    }

    /// Asks what to do with an unfinished import (D40).
    pub(super) fn ask_about_resume(&self, comparison: Comparison, source: Source) {
        let (heading, body) = resume_texts(&comparison, &source);
        let dialog = adw::AlertDialog::new(Some(&heading), Some(&body));
        dialog.add_response("later", &gettext("_Not Now"));
        dialog.add_response("end", &gettext("_Abandon the Rest"));
        if comparison.left > 0 {
            dialog.add_response("finish", &finish_label(&comparison));
            dialog.set_response_appearance("finish", adw::ResponseAppearance::Suggested);
            dialog.set_default_response(Some("finish"));
        }
        dialog.set_close_response("later");
        dialog.connect_response(
            None,
            glib::clone!(
                #[weak(rename_to = window)]
                self,
                move |_, response| match response {
                    "finish" => window.go_on(comparison.clone(), &source, Resume::Finish),
                    "end" => window.go_on(comparison.clone(), &source, Resume::End),
                    _ => {
                        window
                            .imp()
                            .resume_later
                            .borrow_mut()
                            .insert(comparison.import);
                    }
                }
            ),
        );
        dialog.present(Some(self));
    }

    /// Asks whether to end import `import`, whose card is not there, with
    /// what it has (D111).
    pub(super) fn ask_to_abandon(&self, import: i64) {
        let dialog = adw::AlertDialog::new(
            Some(&gettext("Abandon the Rest of This Import?")),
            Some(&gettext(
                "You will not be able to finish this import later. Its unfinished temporary files will be deleted. Files that were already copied will stay on the disk.",
            )),
        );
        dialog.add_response("cancel", &gettext("_Cancel"));
        dialog.add_response("abandon", &gettext("_Abandon the Rest"));
        dialog.set_response_appearance("abandon", adw::ResponseAppearance::Destructive);
        dialog.set_default_response(Some("cancel"));
        dialog.set_close_response("cancel");
        dialog.connect_response(
            Some("abandon"),
            glib::clone!(
                #[weak(rename_to = window)]
                self,
                move |_, _| window.abandon_import(import)
            ),
        );
        dialog.present(Some(self));
    }

    fn abandon_import(&self, import: i64) {
        // The card may be back, and the import under way.
        if self.import_is_running() {
            return;
        }
        let window = self.downgrade();
        #[cfg(debug_assertions)]
        let working = self.working("abandoning an import");
        glib::spawn_future_local(async move {
            #[cfg(debug_assertions)]
            let _working = working;
            let abandoned = gio::spawn_blocking(move || {
                let database = Database::open(&db::default_path())?;
                match database.import_to_go_on(import)? {
                    Some(unfinished) => import::abandon(&database, &unfinished),
                    None => Ok(()),
                }
            })
            .await;
            let Some(window) = window.upgrade() else {
                return;
            };
            match abandoned {
                Ok(Ok(())) if window.summary_import() == Some(import) => {
                    // There is nothing to finish any more.
                    window.leave_summary_to_cards();
                    window.update_content();
                    window.import_next();
                }
                Ok(Ok(())) => {}
                Ok(Err(CannotAbandon::Destination(e))) => {
                    window.toast(&refused_text(&Refused::Destination(e)));
                }
                Ok(Err(CannotAbandon::Database(e))) => {
                    glib::g_warning!("harvest", "cannot abandon the import: {e}");
                    window.toast(&cannot_write_text(&e));
                }
                Err(_) => glib::g_warning!("harvest", "abandoning the import stopped"),
            }
            window.refresh_journal();
        });
    }

    /// Lets the files under way finish; the rest stay for later.
    pub(super) fn stop_import(&self) {
        let imp = self.imp();
        if let Some(job) = imp.job.borrow().as_ref() {
            job.stop.store(true, Ordering::Relaxed);
        }
        imp.progress_page.set_stopping();
        self.action_set_enabled("win.stop-import", false);
    }

    pub(super) fn update_import_actions(&self) {
        let running = self.import_is_running();
        let deleting = self.deletion_is_running();
        // One import at a time (D51), and no deletion meanwhile.
        self.action_set_enabled("win.finish-import", !running && !deleting);
        self.action_set_enabled("win.try-import-again", !running && !deleting);
        self.action_set_enabled("win.abandon-import", !running && !deleting);
        self.action_set_enabled("win.stop-deleting", deleting);
        self.show_gates();
        self.pause_browsing_for_import(running);
        self.update_rename_lock();
        self.upload_again();
        if !running && self.imp().recognize_later.take() {
            self.recognize_again();
        }
        self.action_set_enabled("win.stop-import", running);
        let summary = !running && !deleting && self.imp().job.borrow().is_some();
        self.action_set_enabled("win.close-summary", summary);
        self.action_set_enabled("win.resume-import", summary);
        self.update_preferences();
        self.update_bar();
        self.update_eject();
    }

    /// Takes over the Import view for source `index` if an import of it is
    /// shown, or if its source is gone.
    pub(super) fn shows_job(&self, index: Option<usize>) -> bool {
        let imp = self.imp();
        let job = imp.job.borrow();
        let Some(job) = job.as_ref().filter(|job| job.shown) else {
            return false;
        };
        let sources = imp.sources.borrow();
        let here = index.is_some_and(|i| sources[i].source.path == job.source);
        if !here && sources.iter().any(|e| e.source.path == job.source) {
            return false;
        }
        let (page, title) = if job.running {
            (
                "progress",
                gettext("Importing From {source}").replace("{source}", &job.label),
            )
        } else {
            ("summary", job.ended.clone())
        };
        imp.source_stack.set_visible_child_name(page);
        imp.window_title.set_title(&title);
        imp.window_title.set_subtitle("");
        true
    }

    /// Before the window closes: during an import it asks, and if so, the
    /// window closes once the file under way is done (D38). `true` when
    /// the window is to stay for now.
    pub(super) fn asks_before_closing(&self) -> bool {
        if self.stops_deletion_before_closing() || self.asks_before_closing_rename() {
            return true;
        }
        if !self.import_is_running() {
            return false;
        }
        let closing = self
            .imp()
            .job
            .borrow()
            .as_ref()
            .is_some_and(|job| job.close_after);
        if !closing && self.visible_dialog().is_none() {
            self.ask_to_stop();
        }
        true
    }

    fn ask_to_stop(&self) {
        let (card, phone) =
            (self.imp().job.borrow().as_ref()).map_or((true, false), |job| (job.card, job.phone));
        let body = if phone {
            gettext(
                "The current file will be finished first. The rest stays on the iPhone, and the import can be finished later.",
            )
        } else if card {
            gettext(
                "The current file will be finished first. The rest stays on the card, and the import can be finished later.",
            )
        } else {
            gettext(
                "The current file will be finished first. The rest stays in the folder, and the import can be finished later.",
            )
        };
        self.ask_to_stop_and_close(
            &gettext("Stop the Import?"),
            &body,
            &gettext("_Keep Importing"),
            |window| {
                if let Some(job) = window.imp().job.borrow_mut().as_mut() {
                    job.close_after = true;
                }
                window.stop_import();
            },
        );
    }

    /// Asks whether to stop the work under way and close: going on is what
    /// Enter and Escape choose; `stop` is what stopping does.
    pub(super) fn ask_to_stop_and_close(
        &self,
        heading: &str,
        body: &str,
        keep: &str,
        stop: impl Fn(&Self) + 'static,
    ) {
        let dialog = adw::AlertDialog::new(Some(heading), Some(body));
        dialog.add_response("keep", keep);
        dialog.add_response("stop", &gettext("_Stop and Close"));
        dialog.set_response_appearance("stop", adw::ResponseAppearance::Destructive);
        dialog.set_default_response(Some("keep"));
        dialog.set_close_response("keep");
        dialog.connect_response(
            Some("stop"),
            glib::clone!(
                #[weak(rename_to = window)]
                self,
                move |_, _| stop(&window)
            ),
        );
        dialog.present(Some(self));
    }

    fn show_alert(&self, title: &str, body: &str) {
        let dialog = adw::AlertDialog::new(Some(title), Some(body));
        dialog.add_response("close", &gettext("_Close"));
        dialog.present(Some(self));
    }
}

/// The heading and text of the question about an unfinished import.
fn resume_texts(comparison: &Comparison, source: &Source) -> (String, String) {
    let total = count(comparison.total);
    if comparison.changed.is_empty() {
        let body = ngettext(
            "{left} of {total} file is left to copy.",
            "{left} of {total} files are left to copy.",
            total,
        )
        .replace("{left}", &comparison.left.to_string())
        .replace("{total}", &comparison.total.to_string());
        return (
            gettext("Finish the Import From {source}?").replace("{source}", &source.name),
            body,
        );
    }
    let heading = if source.is_phone() {
        // Translators: {source} is the name of an iPhone.
        gettext("The Contents of {source} Changed")
    } else if source.is_card() {
        gettext("The Contents of Card {source} Changed")
    } else {
        gettext("The Contents of Folder {source} Changed")
    }
    .replace("{source}", &source.name);
    let body = ngettext(
        "{n} of {total} file is gone or changed. The copied files stay on the disk.",
        "{n} of {total} files are gone or changed. The copied files stay on the disk.",
        total,
    )
    .replace("{n}", &comparison.changed.len().to_string())
    .replace("{total}", &comparison.total.to_string());
    (heading, body)
}

/// “Finish” or “Finish 118 Unchanged”.
fn finish_label(comparison: &Comparison) -> String {
    if comparison.changed.is_empty() {
        return gettext("_Finish");
    }
    ngettext(
        "_Finish {n} Unchanged",
        "_Finish {n} Unchanged",
        count(comparison.left),
    )
    .replace("{n}", &comparison.left.to_string())
}

/// “LUMIX → ~/Pictures · 16.1 GB” of the files copied, the time still to
/// come.
pub(super) fn summary_details(
    label: &str,
    destination: &std::path::Path,
    files: &[db::FileRecord],
) -> SummaryDetails {
    let copied = files.iter().filter(|f| f.state.has_copy());
    let size: u64 = copied.map(|f| f.size).sum();
    SummaryDetails {
        source: label.to_owned(),
        destination: destination.to_owned(),
        shown_destination: sources::display_path(destination, &glib::home_dir()),
        size: glib::format_size(size).to_string(),
        time: None,
    }
}

/// Why an import did not start, for people.
pub(super) fn refused_text(refused: &Refused) -> String {
    match refused {
        Refused::Pattern(error) => pattern_problem(error),
        Refused::SessionsWithoutName(n) => ngettext(
            "The pattern has {session}, and {n} shot has no session name.",
            "The pattern has {session}, and {n} shots have no session name.",
            count(*n),
        )
        .replace("{n}", &n.to_string()),
        Refused::NoSpace { needed, free } => {
            // Translators: the space an import needs, with its margin.
            gettext("The import needs {needed}, and the disk has {free} free.")
                .replace("{needed}", &glib::format_size(*needed))
                .replace("{free}", &glib::format_size(*free))
        }
        Refused::TooLargeForFat(names) => {
            // Translators: {files} is a list of file names.
            gettext(
                "The destination is a FAT disk, which cannot hold files of 4 GiB or more: {files}",
            )
            .replace("{files}", &names.join(", "))
        }
        Refused::CannotKeepFiles => {
            gettext("The destination cannot refuse to overwrite a file, so nothing was copied.")
        }
        Refused::NoAccess(path) => {
            gettext(
                // Translators: in Flatpak; {path} is the destination folder,
                // such as “~/Pictures”.
                "Harvest has no access to {path}. The copies would be gone once it closes, so nothing was imported. Choose the destination folder again, or allow Harvest to access it.",
            )
            .replace("{path}", &sources::display_path(path, &glib::home_dir()))
        }
        Refused::Destination(e) => {
            // Translators: {reason} is an error of the system.
            gettext("Cannot use the destination: {reason}").replace("{reason}", &system_said(e))
        }
    }
}

fn pattern_problem(error: &PatternError) -> String {
    crate::ui::path_preview::error_text(error)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{FileRecord, FileState};

    #[test]
    fn the_size_of_an_import_is_that_of_the_files_copied() {
        let file = |state| FileRecord {
            id: 1,
            position: 0,
            shot: 0,
            source_path: "DCIM/100/P1.JPG".to_owned(),
            size: 1000,
            mtime_ns: 0,
            target_path: "P1.JPG".to_owned(),
            sha1: None,
            state,
            duplicate: false,
            error: None,
            source_changed: false,
            session: None,
        };
        let files = [
            FileState::Verified,
            FileState::Uploaded,
            FileState::DeletedFromCard,
            FileState::Pending,
            FileState::Error,
        ]
        .map(file);
        let details = summary_details("LUMIX", std::path::Path::new("/photos"), &files);
        assert_eq!(details.size, glib::format_size(3000));
    }
}
