// SPDX-License-Identifier: GPL-3.0-or-later

//! The Log view (D50, docs/makiety/README.md, 07): the imports, the latest
//! first, under the month they started in, and the details of one in the
//! layout of the summary of an import (D45), with the button back and its
//! title in the header bar of the window. Over the list, only while the
//! photos on disk are looked through, how far that got (D49). The list is
//! read from the database when the view is shown and when an import ends,
//! on another thread: with a long history that takes a moment.

use std::path::{Path, PathBuf};
use std::time::Instant;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::{gettext, ngettext};
use gtk::{gio, glib};

use super::HarvestWindow;
use super::clock::{capitalized, clock_text, day_with_year, short_day};
use super::job::{Asked, summary_details};
use crate::dates::LocalTime;
use crate::db::{
    self, Database, DbError, ImportListing, ImportState, RenameListing, RenameState, Unfinished,
};
use crate::import;
use crate::sources::{self, Source};
use crate::ui::import_summary::{GoOn, SummaryDetails, SummaryFacts, go_on_label};
use crate::ui::preview::Preview;
use crate::ui::upload_group::waiting_text;
use crate::ui::{count, database_said, folder_away_text, time_text};

/// A row of the list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct JournalRow {
    import: ImportListing,
    /// It stopped and its source is there: it can be finished.
    finish: bool,
}

impl JournalRow {
    pub(super) fn id(&self) -> i64 {
        self.import.id
    }
}

/// What the list of the Log is made of.
type Read = Result<(Vec<ImportListing>, Vec<RenameListing>), DbError>;

/// How the list of the Log is read.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Reading {
    #[default]
    Idle,
    UnderWay,
    /// Something changed meanwhile: it is read once more after that.
    Again,
}

/// The name of the widget of a row of the list (debug builds look for it).
pub(super) const ROW_NAME: &str = "journal-row";

impl HarvestWindow {
    pub(super) fn setup_journal(&self) {
        let imp = self.imp();
        // Not known to be empty until it is read.
        imp.journal_stack.set_visible_child_name("imports");
        imp.journal_list.set_factory(Some(&row_factory()));
        imp.journal_list.set_header_factory(Some(&month_factory()));
        imp.journal_list.connect_activate(glib::clone!(
            #[weak(rename_to = window)]
            self,
            move |_, position| window.open_import_at(position)
        ));
        imp.journal_view.connect_visible_page_notify(glib::clone!(
            #[weak(rename_to = window)]
            self,
            move |view| {
                let tag = view.visible_page_tag();
                if tag.as_deref() != Some("details") {
                    window.imp().journal_shown.replace(None);
                }
                if tag.as_deref() != Some("rename") {
                    window.imp().journal_rename.replace(None);
                }
                if !matches!(tag.as_deref(), Some("details" | "rename")) {
                    window.show_journal();
                }
                window.update_content();
            }
        ));
        imp.view_stack
            .connect_visible_child_name_notify(glib::clone!(
                #[weak(rename_to = window)]
                self,
                move |stack| {
                    if stack.visible_child_name().as_deref() == Some("log") {
                        window.show_journal();
                    }
                }
            ));
        self.action_set_enabled("win.journal-back", false);
        for tag in ["details", "rename"] {
            if let Some(page) = imp.journal_view.find_page(tag) {
                page.connect_shown(glib::clone!(
                    #[weak(rename_to = window)]
                    self,
                    move |_| window.focus_journal_page()
                ));
            }
        }
        // A narrow window has no room for the time in the title.
        imp.switcher_bar.connect_reveal_notify(glib::clone!(
            #[weak(rename_to = window)]
            self,
            move |_| window.update_content()
        ));
        self.show_journal();
    }

    /// Reads the imports again into the list, unless the details of one
    /// are shown, on another thread; until then the list is as it was.
    pub(super) fn show_journal(&self) {
        let imp = self.imp();
        if imp.journal_shown.borrow().is_some() {
            return;
        }
        if imp.journal_reading.get() != Reading::Idle {
            imp.journal_reading.set(Reading::Again);
            return;
        }
        imp.journal_reading.set(Reading::UnderWay);
        let window = self.downgrade();
        #[cfg(debug_assertions)]
        let working = self.working("reading the Log");
        glib::spawn_future_local(async move {
            #[cfg(debug_assertions)]
            let _working = working;
            let read = gio::spawn_blocking(|| -> Read {
                let database = Database::open(&db::default_path())?;
                Ok((database.imports()?, database.renames()?))
            })
            .await;
            let Some(window) = window.upgrade() else {
                return;
            };
            match read {
                Ok(read) => window.list_journal(read),
                Err(_) => glib::g_warning!("harvest", "the Log was not read: its thread panicked"),
            }
            if window.imp().journal_reading.replace(Reading::Idle) == Reading::Again {
                window.show_journal();
            }
        });
    }

    /// Puts what was read into the list, unless the details of an import
    /// are shown by now; a list with nothing new stays as it is, where it
    /// was scrolled to.
    fn list_journal(&self, read: Read) {
        let imp = self.imp();
        if imp.journal_shown.borrow().is_some() {
            return;
        }
        let started = Instant::now();
        let (mut imports, renames) = match read {
            Ok(read) => {
                imp.journal_banner.set_revealed(false);
                read
            }
            // Said over the Log, and not taken for a Log with nothing in it.
            Err(e) => {
                glib::g_message!("harvest", "cannot read the Log: {e}");
                self.cannot_read_journal(&e);
                return;
            }
        };
        for import in &mut imports {
            self.stop_if_left(import);
        }
        let rows: Vec<JournalRow> = imports
            .into_iter()
            .map(|import| JournalRow {
                finish: import.state == ImportState::Interrupted
                    && self.source_of(&import).is_some(),
                import,
            })
            .collect();
        let empty = rows.is_empty() && renames.is_empty();
        imp.journal_stack
            .set_visible_child_name(if empty { "empty" } else { "imports" });
        let shown = imp.journal_rows.replace(rows.clone());
        let renames_shown = imp.journal_renames.replace(renames.clone());
        let same_renames = renames_shown == renames;
        if same_renames && (shown == rows || self.replace_rows(&shown, &rows)) {
            return;
        }
        // Imports and renames together, the latest first.
        let mut entries: Vec<(i64, glib::BoxedAnyObject)> = (rows.into_iter())
            .map(|row| (row.import.started_at, glib::BoxedAnyObject::new(row)))
            .chain(
                renames
                    .into_iter()
                    .map(|r| (r.started_at, glib::BoxedAnyObject::new(r))),
            )
            .collect();
        entries.sort_by_key(|(at, _)| std::cmp::Reverse(*at));
        let months = gio::ListStore::new::<gio::ListStore>();
        let mut current: Option<(String, gio::ListStore)> = None;
        for (at, entry) in entries {
            let month = month_text(at);
            if current.as_ref().is_none_or(|(m, _)| *m != month) {
                if let Some((_, store)) = current.take() {
                    months.append(&store);
                }
                current = Some((month, gio::ListStore::new::<glib::BoxedAnyObject>()));
            }
            if let Some((_, store)) = &current {
                store.append(&entry);
            }
        }
        if let Some((_, store)) = current {
            months.append(&store);
        }
        let flat = gtk::FlattenListModel::new(Some(months));
        imp.journal_list
            .set_model(Some(&gtk::NoSelection::new(Some(flat))));
        glib::g_debug!(
            "harvest",
            "the Log listed in {:.1} ms",
            started.elapsed().as_secs_f64() * 1000.0
        );
    }

    /// An import left running by a program that ended has stopped.
    fn stop_if_left(&self, import: &mut ImportListing) {
        if import.state == ImportState::Running && !self.import_is_running() {
            import.state = ImportState::Interrupted;
        }
    }

    /// Counts the files that wait for their upload again, under the rows.
    pub(super) fn show_waiting(&self) {
        // The Log is read again once it is shown.
        if !self.shows_view("log") {
            return;
        }
        // What is being read may have the numbers from before.
        if self.imp().journal_reading.get() != Reading::Idle {
            self.imp().journal_reading.set(Reading::Again);
            return;
        }
        let Some(Ok(waiting)) = self.with_database(|db| db.waiting_by_import()) else {
            return;
        };
        let shown = self.imp().journal_rows.borrow().clone();
        let mut rows = shown.clone();
        for row in &mut rows {
            row.import.waiting = waiting.get(&row.import.id).copied().unwrap_or(0);
        }
        if rows == shown {
            return;
        }
        if self.replace_rows(&shown, &rows) {
            self.imp().journal_rows.replace(rows);
        } else {
            self.show_journal();
        }
    }

    /// Puts the rows that changed in the place of those `shown`, between the
    /// renames, so that the list stays where it was scrolled to; false
    /// unless the imports are the same.
    fn replace_rows(&self, shown: &[JournalRow], rows: &[JournalRow]) -> bool {
        let same = shown.iter().map(|row| row.import.id);
        if shown.is_empty() || !same.eq(rows.iter().map(|row| row.import.id)) {
            return false;
        }
        let Some(flat) = self
            .imp()
            .journal_list
            .model()
            .and_downcast::<gtk::NoSelection>()
            .and_then(|model| model.model())
            .and_downcast::<gtk::FlattenListModel>()
        else {
            return false;
        };
        // The months the rows are under, and how many of a month were so far.
        let mut month: Option<(gio::ListModel, u32)> = None;
        let mut pairs = shown.iter().zip(rows);
        for (position, entry) in (0..).zip(flat.iter::<glib::Object>().flatten()) {
            let Some(store) = flat.model_for_item(position) else {
                return false;
            };
            let at = match month.take() {
                Some((current, at)) if current == store => at + 1,
                _ => 0,
            };
            let is_import = (entry.downcast_ref::<glib::BoxedAnyObject>())
                .is_some_and(|entry| entry.try_borrow::<JournalRow>().is_ok());
            if is_import
                && let Some((old, new)) = pairs.next()
                && old != new
                && let Some(store) = store.downcast_ref::<gio::ListStore>()
            {
                store.splice(at, 1, &[glib::BoxedAnyObject::new(new.clone())]);
            }
            month = Some((store, at));
        }
        true
    }

    /// Shows the details of the import at `position` of the list.
    pub(crate) fn open_import_at(&self, position: u32) {
        let imp = self.imp();
        let entry = imp
            .journal_list
            .model()
            .and_then(|m| m.item(position))
            .and_downcast::<glib::BoxedAnyObject>();
        if let Some(rename) = entry
            .as_ref()
            .and_then(|o| o.try_borrow::<RenameListing>().ok().map(|r| r.clone()))
        {
            self.open_rename(rename);
            return;
        }
        let import = entry.and_then(|o| o.try_borrow::<JournalRow>().ok().map(|row| row.id()));
        if let Some(import) = import {
            self.open_logged_import(import);
        }
    }

    /// Shows the details of import `import`, unless it is under way: that
    /// one shows its own screen on its source. False when it is not shown.
    pub(super) fn open_logged_import(&self, import: i64) -> bool {
        let read = self.read_database_or_tell(|database| database.import_listing(import));
        let Some(mut import) = read.flatten() else {
            return false;
        };
        self.stop_if_left(&mut import);
        if import.state == ImportState::Running || !self.show_details(import) {
            return false;
        }
        let view = &self.imp().journal_view;
        if view.visible_page_tag().as_deref() != Some("details") {
            view.push_by_tag("details");
        }
        true
    }

    /// The page of details has the focus once it is on screen, so that
    /// Escape and Alt+← go back from wherever the focus was. GTK moves it
    /// first to the child that had it last: a page that went with the focus
    /// still in it, or a button hidden since, is not one it can move it to,
    /// and the focus would stay where it was. The page starts from its first
    /// widget instead; with none, the focus stays.
    fn focus_journal_page(&self) {
        let view = &self.imp().journal_view;
        let Some(page) = view.visible_page() else {
            return;
        };
        let focus = RootExt::focus(self);
        if focus.as_ref().is_some_and(|f| f.is_ancestor(&page)) {
            return;
        }
        RootExt::set_focus(self, None::<&gtk::Widget>);
        crate::ui::forget_focus(view.upcast_ref());
        if !view.child_focus(gtk::DirectionType::TabForward) {
            RootExt::set_focus(self, focus.as_ref());
        }
    }

    /// The banner over the Log says why it cannot be read; what it listed
    /// stays, and the empty state is not shown.
    fn cannot_read_journal(&self, error: &DbError) {
        let imp = self.imp();
        imp.journal_banner
            .set_title(&glib::markup_escape_text(&cannot_read_text(error)));
        imp.journal_banner.set_visible(true);
        imp.journal_banner.set_revealed(true);
        if imp.journal_stack.visible_child_name().as_deref() == Some("empty") {
            imp.journal_stack.set_visible_child_name("imports");
        }
    }

    /// Reads the imports again, and the import whose details are shown.
    pub(super) fn refresh_journal(&self) {
        let shown = self.imp().journal_shown.borrow().as_ref().map(|i| i.id);
        let Some(shown) = shown else {
            self.show_journal();
            return;
        };
        if let Some(import) = self.listed_import(shown) {
            self.show_details(import);
        }
    }

    /// Import `id` as the list has it, read alone.
    pub(super) fn listed_import(&self, id: i64) -> Option<ImportListing> {
        self.read_database("the import", |database| database.import_listing(id))?
    }

    /// Fills the page of details with `import`; false when it cannot be
    /// read.
    fn show_details(&self, import: ImportListing) -> bool {
        let imp = self.imp();
        let destination = PathBuf::from(&import.destination);
        let read = self.with_database(|database| {
            let files = database.files(import.id)?;
            let clocks = database.corrected_clocks(import.id)?;
            Ok::<_, DbError>((files, clocks))
        });
        let (files, clocks) = match read {
            Some(Ok(read)) => read,
            Some(Err(e)) => {
                glib::g_warning!("harvest", "cannot read the import: {e}");
                return false;
            }
            None => return false,
        };
        let stopped = matches!(
            import.state,
            ImportState::Interrupted | ImportState::Running
        );
        // Copies moved since are no failure of the import: they are not
        // looked for.
        let mut outcome = import::counted(&files);
        outcome.interrupted = stopped;
        let details = SummaryDetails {
            time: import.took.map(|seconds| time_text(seconds.max(1))),
            ..summary_details(&import.source_label, &destination, &files)
        };
        let try_again = (import.to_try_again > 0 && !stopped).then_some(import.to_try_again);
        let go_on = (stopped || try_again.is_some()).then(|| GoOn {
            import: import.id,
            try_again,
            absent: self.source_of(&import).is_none().then(|| {
                absent_text(
                    (import.card, import.is_phone()),
                    &import.source_label,
                    try_again.is_some(),
                )
            }),
        });
        imp.journal_summary.show_in_log(
            &SummaryFacts {
                outcome,
                files,
                details,
                root: PathBuf::from(&import.source_path),
                card: import.card,
                phone: import.is_phone(),
                clocks,
            },
            go_on.as_ref(),
        );
        // What a screen reader calls the page.
        if let Some(page) = imp.journal_view.find_page("details") {
            page.set_title(&details_title(&import, false));
        }
        let other = imp.journal_shown.borrow().as_ref().map(|i| i.id) != Some(import.id);
        let import_id = import.id;
        imp.journal_shown.replace(Some(import));
        if other {
            // Until its own is known.
            imp.journal_summary.show_gate(None);
        } else {
            self.show_gate(import_id);
        }
        self.show_gates();
        self.show_uploads();
        true
    }

    /// The source `import` is from, when it is there: its card in the
    /// reader, or its folder (D51).
    pub(super) fn source_of(&self, import: &ImportListing) -> Option<Source> {
        if !import.card {
            let path = PathBuf::from(&import.source_path);
            return path.is_dir().then(|| Source::folder(path));
        }
        let sources = self.imp().sources.borrow();
        sources
            .iter()
            .map(|entry| &entry.source)
            .find(|s| s.is_card() && is_its_card(import, s.uuid().as_deref(), &s.name))
            .cloned()
    }

    /// “Finish” or “Try 2 Files Again” of an import of the Log: compared
    /// with its source where that is now, it goes on there (D51).
    pub(super) fn go_on_from_log(&self, import: i64, try_again: bool) {
        if self.import_is_running() {
            return;
        }
        let Some(found) = self.source_to_go_on(import) else {
            return;
        };
        match found {
            (Some(source), Some(to_go_on)) => {
                let asked = if try_again {
                    Asked::ToTryAgain
                } else {
                    Asked::ToFinish
                };
                self.compare_and_go_on(to_go_on, source, asked);
            }
            // Gone since: the Log says so.
            _ => self.refresh_journal(),
        }
    }

    /// The source of `import`, where that is now, and what goes on with it;
    /// `None` when it cannot be read, which is told.
    pub(super) fn source_to_go_on(
        &self,
        import: i64,
    ) -> Option<(Option<Source>, Option<Unfinished>)> {
        let (listing, to_go_on) = self.read_database_or_tell(|database| {
            Ok((
                database.import_listing(import)?,
                database.import_to_go_on(import)?,
            ))
        })?;
        let source = listing.and_then(|listing| self.source_of(&listing));
        Some((source, to_go_on))
    }

    /// “Open in Files” on the details of an import, or on the summary: where
    /// its copies went.
    pub(super) fn open_destination(&self) {
        let imp = self.imp();
        let destination = if self.shows_view("log") {
            (imp.journal_shown.borrow().as_ref()).map(|import| PathBuf::from(&import.destination))
        } else {
            self.job_destination()
        };
        if let Some(folder) = destination {
            self.open_folder(&folder);
        }
    }

    /// “Open in Files”: `folder` in the file manager, or a toast that it is
    /// not there any more.
    pub(super) fn open_folder(&self, folder: &Path) {
        if !folder.is_dir() {
            self.toast(&folder_gone_text(folder));
            return;
        }
        let launcher = gtk::FileLauncher::new(Some(&gio::File::for_path(folder)));
        launcher.launch(Some(self), gio::Cancellable::NONE, |result| {
            if let Err(e) = result {
                glib::g_message!("harvest", "cannot open the folder: {e}");
            }
        });
    }

    /// “Back” in the header bar, and Escape, on the details of an import
    /// or of a rename.
    pub(super) fn journal_back(&self) {
        let imp = self.imp();
        let tag = imp.journal_view.visible_page_tag();
        if matches!(tag.as_deref(), Some("details" | "rename")) {
            imp.journal_view.pop();
        }
    }

    /// The title of the window on the Log view while it shows the details
    /// of an import.
    fn journal_title(&self) -> Option<String> {
        let imp = self.imp();
        let on_log = self.shows_view("log");
        let narrow = self.is_narrow();
        let shown = imp.journal_shown.borrow();
        let rename = imp.journal_rename.borrow();
        let renamed = rename.as_ref().filter(|_| on_log).map(|r| {
            local_time(r.started_at)
                .map_or_else(String::new, |(date, time)| title_day(&date, &time, narrow))
        });
        shown
            .as_ref()
            .filter(|_| on_log)
            .map(|import| details_title(import, narrow))
            .or(renamed)
    }

    /// Shows “Back” with the details of an import, and gives the title the
    /// window has then. The title takes the place of the view switcher there,
    /// as on any page with “Back”, and in a narrow window.
    pub(super) fn update_journal_header(&self) -> Option<String> {
        let imp = self.imp();
        let title = self.journal_title();
        imp.journal_back.set_visible(title.is_some());
        if title.is_some() || self.is_narrow() {
            imp.title_stack.set_visible_child(&*imp.window_title);
        } else {
            imp.title_stack.set_visible_child(&*imp.view_switcher);
        }
        self.action_set_enabled("win.journal-back", title.is_some());
        title
    }

    /// The line over the list while the photos on disk are looked through.
    pub(super) fn show_browsing(&self) {
        let imp = self.imp();
        // Nothing to tell until some are known or found.
        let progress = imp.browsing_progress.get().filter(|(_, of)| *of > 0);
        imp.browsing_line.set_visible(progress.is_some());
        if let Some((done, estimate)) = progress {
            imp.browsing_label.set_label(&browsing_text(done, estimate));
        }
    }

    /// The titles of the rows of the list, and the import whose details are
    /// shown, by its title (debug builds, for the tour).
    #[cfg(debug_assertions)]
    pub(super) fn journal_rows(&self) -> (Vec<String>, Option<String>) {
        let imp = self.imp();
        let rows = imp
            .journal_list
            .model()
            .map(|model| {
                (0..model.n_items())
                    .filter_map(|i| model.item(i).and_downcast::<glib::BoxedAnyObject>())
                    .map(|o| match o.try_borrow::<JournalRow>() {
                        Ok(row) => title_text(&row.import),
                        Err(_) => o
                            .try_borrow::<RenameListing>()
                            .map(|r| rename_title(&r))
                            .unwrap_or_default(),
                    })
                    .collect()
            })
            .unwrap_or_default();
        (rows, self.journal_title())
    }

    /// The import of row `position` of the Log and the import whose details
    /// are shown (debug builds, for the tour).
    #[cfg(debug_assertions)]
    pub(super) fn journal_row_and_shown(&self, position: u32) -> (Option<i64>, Option<i64>) {
        let imp = self.imp();
        let row = (imp.journal_list.model())
            .and_then(|model| model.item(position))
            .and_downcast::<glib::BoxedAnyObject>()
            .and_then(|o| o.try_borrow::<JournalRow>().ok().map(|row| row.import.id));
        let shown = imp.journal_shown.borrow().as_ref().map(|import| import.id);
        (row, shown)
    }
}

/// Why the Log cannot be read.
pub(super) fn cannot_read_text(error: &DbError) -> String {
    // Translators: over the Log; {error} is what the system said.
    gettext("The Log cannot be read: {error}").replace("{error}", &database_said(error))
}

/// The local time of `unix` seconds, as a camera would note it.
fn local_time(unix: i64) -> Option<(glib::DateTime, LocalTime)> {
    let date = glib::DateTime::from_unix_local(unix).ok()?;
    let time = LocalTime {
        year: date.year(),
        month: u8::try_from(date.month()).ok()?,
        day: u8::try_from(date.day_of_month()).ok()?,
        hour: u8::try_from(date.hour()).ok()?,
        minute: u8::try_from(date.minute()).ok()?,
        second: u8::try_from(date.second()).ok()?,
        subsec: None,
    };
    Some((date, time))
}

/// “November 2026”: the header of the imports of a month.
fn month_text(unix: i64) -> String {
    // Translators: the month of the imports under it in the Log, in the
    // codes of g_date_time_format(): %OB is the name of the month on its
    // own, in Polish the nominative “listopad”.
    let format = gettext("%OB %Y");
    let text = local_time(unix)
        .and_then(|(date, _)| date.format(&format).ok())
        .map(|s| s.to_string())
        .unwrap_or_default();
    capitalized(&text)
}

/// “LUMIX → ~/Pictures”, “Folder “photos” → ~/Pictures”.
fn title_text(import: &ImportListing) -> String {
    let source = if import.card {
        import.source_label.clone()
    } else {
        // Translators: a folder imported from, in the Log.
        gettext("Folder “{name}”").replace("{name}", &import.source_label)
    };
    let destination = sources::display_path(Path::new(&import.destination), &glib::home_dir());
    format!("{source} → {destination}")
}

/// “November 25, 14:02”: the local time of `unix` seconds.
pub(crate) fn day_and_time(unix: i64) -> String {
    local_time(unix).map_or_else(String::new, |(date, time)| {
        // Translators: the day of an import in the Log, in the codes of
        // g_date_time_format(): in Polish “%-d %B”.
        let format = gettext("%B %-d");
        let day = date
            .format(&format)
            .map(|s| s.to_string())
            .unwrap_or_default();
        format!("{day}, {}", clock_text(&time))
    })
}

/// “November 25, 14:02”, “307 of 310 files”, “16.1 GB”: the parts of the
/// subtitle of a row.
fn subtitle_parts(import: &ImportListing) -> Vec<String> {
    let when = day_and_time(import.started_at);
    let files = match import.state {
        ImportState::Interrupted => ngettext(
            "stopped: {done} of {n} file",
            "stopped: {done} of {n} files",
            count(import.files),
        ),
        ImportState::Running => ngettext(
            "importing: {done} of {n} file",
            "importing: {done} of {n} files",
            count(import.files),
        ),
        _ if import.copied < import.files => ngettext(
            "{done} of {n} file",
            "{done} of {n} files",
            count(import.files),
        ),
        _ => ngettext("{n} file", "{n} files", count(import.files)),
    }
    .replace("{done}", &import.copied.to_string())
    .replace("{n}", &import.files.to_string());
    let mut parts = vec![when, files];
    if !matches!(
        import.state,
        ImportState::Interrupted | ImportState::Running
    ) {
        parts.push(glib::format_size(import.size).to_string());
    }
    parts.retain(|p| !p.is_empty());
    parts
}

/// The card with this UUID and label is the one `import` is from; an iPhone
/// is told by its UDID alone, for it can be renamed.
fn is_its_card(import: &ImportListing, uuid: Option<&str>, label: &str) -> bool {
    import.card
        && import.source_uuid.as_deref() == uuid
        && (import.is_phone() || import.source_label == label)
}

/// What an import waits for while its source, a card or a folder, is not
/// there: to be finished or tried again.
pub(super) fn absent_text((card, phone): (bool, bool), source: &str, try_again: bool) -> String {
    let text = match (card, try_again) {
        // Translators: on a stopped import; {source} is the name of its iPhone.
        (_, false) if phone => gettext("Connect {source} to finish the import."),
        // Translators: on an import with files that could not be copied;
        // {source} is the name of its iPhone.
        (_, true) if phone => gettext("Connect {source} to try again."),
        // Translators: on a stopped import; {source} is the name of its card.
        (true, false) => gettext("Insert card {source} to finish the import."),
        // Translators: on an import with files that could not be copied.
        (true, true) => gettext("Insert card {source} to try again."),
        (false, _) => return folder_away_text(source),
    };
    text.replace("{source}", source)
}

/// “3 files were not copied”, when some were not.
fn failed_text(import: &ImportListing) -> Option<String> {
    (import.failed > 0).then(|| {
        ngettext(
            "{n} file was not copied",
            "{n} files were not copied",
            count(import.failed),
        )
        .replace("{n}", &import.failed.to_string())
    })
}

/// “LUMIX · November 25, 2026, 14:02”: the title of the details, in
/// a narrow window “LUMIX · Nov 25, 2026”.
fn details_title(import: &ImportListing, narrow: bool) -> String {
    let when = local_time(import.started_at)
        .map_or_else(String::new, |(date, time)| title_day(&date, &time, narrow));
    format!("{} · {when}", import.source_label)
}

/// “November 25, 2026, 14:02”; in a narrow window, which has no room for it,
/// “Nov 25, 2026”.
fn title_day(date: &glib::DateTime, time: &LocalTime, narrow: bool) -> String {
    if narrow {
        short_day(time)
    } else {
        format!("{}, {}", day_with_year(date), clock_text(time))
    }
}

/// “Rename in ~/Pictures/2024”: a rename in the Log.
pub(super) fn rename_title(rename: &RenameListing) -> String {
    let folder = sources::display_path(Path::new(&rename.root), &glib::home_dir());
    // Translators: a rename of files in the Log; {folder} is where.
    gettext("Rename in {folder}").replace("{folder}", &folder)
}

/// “November 30, 18:03”, “312 files”, “undone”: the subtitle of a rename.
pub(super) fn rename_subtitle(rename: &RenameListing) -> String {
    let n = count(rename.files);
    let files = ngettext("{n} file", "{n} files", n).replace("{n}", &rename.files.to_string());
    let mut parts = vec![day_and_time(rename.started_at), files];
    if rename.state == RenameState::Undone {
        parts.push(if rename.back == rename.files {
            // Translators: a rename in the Log that was undone.
            gettext("undone")
        } else {
            // Translators: a rename in the Log that was undone but for some
            // files, changed since.
            gettext("undone: {done} of {n}")
                .replace("{done}", &rename.back.to_string())
                .replace("{n}", &rename.files.to_string())
        });
    }
    parts.join("\u{a0}· ")
}

/// A row of the list for a rename: its icon, where, when and how many.
fn show_rename_row(item: &gtk::ListItem, row: &gtk::Widget, rename: &RenameListing) {
    let Some(photo) = row.first_child().and_downcast::<Preview>() else {
        return;
    };
    photo.show_icon("document-edit-symbolic");
    let Some(texts) = photo.next_sibling() else {
        return;
    };
    let (Some(names), Some(finish)) = (texts.first_child(), texts.last_child()) else {
        return;
    };
    finish.set_visible(false);
    let title = names.first_child().and_downcast::<gtk::Label>();
    let subtitle = title.as_ref().and_then(|t| t.next_sibling());
    let waiting = subtitle.as_ref().and_then(|s| s.next_sibling());
    let (title_text, subtitle_text) = (rename_title(rename), rename_subtitle(rename));
    if let Some(label) = title {
        label.set_label(&title_text);
    }
    if let Some(label) = subtitle.and_downcast::<gtk::Label>() {
        label.set_label(&subtitle_text);
    }
    if let Some(waiting) = waiting {
        waiting.set_visible(false);
    }
    if let Some(attention) = names.last_child() {
        attention.set_visible(false);
    }
    item.set_accessible_label(&format!("{title_text}, {subtitle_text}"));
    item.set_activatable(true);
}

/// `12 400`: thousands apart by a narrow no-break space.
fn grouped(n: usize) -> String {
    let digits = n.to_string();
    let mut text = String::new();
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            text.push('\u{202f}');
        }
        text.push(digit);
    }
    text
}

/// “Looking through the photos on disk: 12 400 of about 41 000”.
fn browsing_text(done: usize, estimate: usize) -> String {
    // Translators: over the Log while the photos and videos on the disk are
    // looked through, to know those imported before by other programs.
    gettext("Looking through the photos on disk: {done} of about {total}")
        .replace("{done}", &grouped(done))
        .replace("{total}", &grouped(estimate))
}

fn month_factory() -> gtk::SignalListItemFactory {
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(|_, item| {
        let Some(header) = item.downcast_ref::<gtk::ListHeader>() else {
            return;
        };
        let label = gtk::Label::new(None);
        label.add_css_class("heading");
        label.set_xalign(0.0);
        label.set_margin_top(18);
        label.set_margin_bottom(6);
        label.set_margin_start(12);
        header.set_child(Some(&label));
    });
    factory.connect_bind(|_, item| {
        let Some(header) = item.downcast_ref::<gtk::ListHeader>() else {
            return;
        };
        let (Some(object), Some(label)) = (
            header.item().and_downcast::<glib::BoxedAnyObject>(),
            header.child().and_downcast::<gtk::Label>(),
        ) else {
            return;
        };
        let at = match object.try_borrow::<JournalRow>() {
            Ok(row) => row.import.started_at,
            Err(_) => (object.try_borrow::<RenameListing>())
                .map(|r| r.started_at)
                .unwrap_or_default(),
        };
        label.set_label(&month_text(at));
    });
    factory
}

/// A row: the thumbnail of a file of the import, where from and to, when,
/// its files and their size, what needs a look, and the arrow to the
/// details.
fn row_widget() -> gtk::Grid {
    let photo = Preview::default();
    photo.set_natural_width(48);
    photo.set_valign(gtk::Align::Center);
    let title = gtk::Label::builder()
        .xalign(0.0)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .build();
    let waiting = gtk::Label::builder()
        .xalign(0.0)
        .wrap(true)
        .css_classes(["dimmed"])
        .build();
    let failed = gtk::Label::builder()
        .xalign(0.0)
        .css_classes(["warning"])
        .build();
    let warning = gtk::Image::from_icon_name("dialog-warning-symbolic");
    warning.add_css_class("warning");
    let attention = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    attention.append(&warning);
    attention.append(&failed);
    let subtitle = gtk::Label::builder()
        .xalign(0.0)
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .css_classes(["dimmed"])
        .build();
    let names = gtk::Box::new(gtk::Orientation::Vertical, 2);
    names.append(&title);
    names.append(&subtitle);
    names.append(&waiting);
    names.append(&attention);
    let finish = gtk::Button::builder()
        .valign(gtk::Align::Center)
        .halign(gtk::Align::Start)
        .use_underline(true)
        .css_classes(["pill"])
        .build();
    // Its target, the number of the import, comes with each row.
    finish.set_action_target_value(Some(&0i64.to_variant()));
    finish.set_action_name(Some("win.finish-import"));
    // “Finish” is at the end of the row, or under the subtitle when both
    // do not fit.
    let texts = adw::WrapBox::new();
    texts.set_hexpand(true);
    texts.set_valign(gtk::Align::Center);
    texts.set_child_spacing(12);
    texts.set_line_spacing(2);
    texts.set_justify(adw::JustifyMode::Spread);
    texts.set_justify_last_line(true);
    texts.append(&names);
    texts.append(&finish);
    // A grid: in a box the thumbnail, 3:2 at its width, and the wrapping
    // subtitle make GTK measure the row higher at its least than at its
    // natural size.
    let arrow = gtk::Image::from_icon_name("go-next-symbolic");
    arrow.add_css_class("dimmed");
    let row = gtk::Grid::new();
    row.set_column_spacing(12);
    row.set_widget_name(ROW_NAME);
    row.set_margin_top(6);
    row.set_margin_bottom(6);
    row.set_margin_start(6);
    row.set_margin_end(6);
    row.attach(&photo, 0, 0, 1, 1);
    row.attach(&texts, 1, 0, 1, 1);
    row.attach(&arrow, 2, 0, 1, 1);
    // The row says it all to a screen reader, but the button.
    for part in [
        photo.upcast_ref::<gtk::Widget>(),
        names.upcast_ref(),
        arrow.upcast_ref(),
    ] {
        part.set_accessible_role(gtk::AccessibleRole::Presentation);
    }
    row
}

/// The rows of the list, each shown as its import is now.
fn row_factory() -> gtk::SignalListItemFactory {
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(|_, item| {
        let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        item.set_child(Some(&row_widget()));
    });
    factory.connect_bind(|_, item| {
        let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        let (Some(object), Some(row)) = (
            item.item().and_downcast::<glib::BoxedAnyObject>(),
            item.child(),
        ) else {
            return;
        };
        if let Ok(rename) = object.try_borrow::<RenameListing>() {
            show_rename_row(item, &row, &rename);
            return;
        }
        let Ok(shown) = object.try_borrow::<JournalRow>() else {
            return;
        };
        let import = &shown.import;
        let Some(photo) = row.first_child().and_downcast::<Preview>() else {
            return;
        };
        let Some(texts) = photo.next_sibling() else {
            return;
        };
        let (Some(names), Some(finish)) = (
            texts.first_child(),
            texts.last_child().and_downcast::<gtk::Button>(),
        ) else {
            return;
        };
        finish.set_visible(shown.finish);
        finish.set_label(&go_on_label(None));
        finish.set_action_target_value(Some(&import.id.to_variant()));
        let title = names.first_child().and_downcast::<gtk::Label>();
        let subtitle = title
            .as_ref()
            .and_then(|t| t.next_sibling())
            .and_downcast::<gtk::Label>();
        let waiting = subtitle
            .as_ref()
            .and_then(|s| s.next_sibling())
            .and_downcast::<gtk::Label>();
        let Some(attention) = names.last_child() else {
            return;
        };
        let (title_text, parts, failed) = (
            title_text(import),
            subtitle_parts(import),
            failed_text(import),
        );
        let uploads = (import.waiting > 0).then(|| waiting_text(import.waiting));
        if let Some(label) = title {
            label.set_label(&title_text);
        }
        if let Some(label) = subtitle {
            // A line does not start with the dot.
            label.set_label(&parts.join("\u{a0}· "));
        }
        if let Some(label) = waiting {
            label.set_visible(uploads.is_some());
            label.set_label(uploads.as_deref().unwrap_or_default());
        }
        attention.set_visible(failed.is_some());
        if let Some(label) = attention.last_child().and_downcast::<gtk::Label>() {
            label.set_label(failed.as_deref().unwrap_or_default());
        }
        let mut spoken = format!("{title_text}, {}", parts.join(", "));
        for more in [&uploads, &failed].into_iter().flatten() {
            spoken.push_str(", ");
            spoken.push_str(more);
        }
        item.set_accessible_label(&spoken);
        item.set_activatable(import.state != ImportState::Running);
        match &import.photo {
            Some(file) => {
                let copy = Path::new(&import.destination).join(&file.target_path);
                photo.show(file, Path::new(&import.source_path), copy);
            }
            None => photo.clear(),
        }
    });
    // A row used again does not show the photo of another import meanwhile.
    factory.connect_unbind(|_, item| {
        if let Some(photo) = item
            .downcast_ref::<gtk::ListItem>()
            .and_then(|item| item.child()?.first_child())
            .and_downcast::<Preview>()
        {
            photo.clear();
        }
    });
    factory
}

/// The toast of “Open in Files” when its folder is not there.
pub(super) fn folder_gone_text(folder: &Path) -> String {
    let path = sources::display_path(folder, &glib::home_dir());
    // Translators: the folder of “Open in Files”: the copies of an import
    // went there, or its files were renamed there.
    gettext("Folder {path} is not there").replace("{path}", &path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listing(state: ImportState, files: u64, copied: u64, failed: u64) -> ImportListing {
        ImportListing {
            id: 1,
            started_at: 1_790_000_000,
            took: None,
            card: true,
            source_label: "LUMIX".to_owned(),
            source_uuid: Some("1234-ABCD".to_owned()),
            source_path: "/run/media/u/LUMIX".to_owned(),
            destination: "/mnt/photos".to_owned(),
            state,
            files,
            copied,
            failed,
            to_try_again: failed,
            waiting: 0,
            size: 16_100_000_000,
            photo: None,
        }
    }

    /// The files of an import as its row tells them, after its day.
    #[test]
    fn a_row_tells_the_files_of_its_import_and_those_not_copied() {
        let row = |state, files, copied, failed| {
            let import = listing(state, files, copied, failed);
            (
                subtitle_parts(&import)[1..].join(" · "),
                failed_text(&import),
            )
        };
        let size = "16.1\u{a0}GB";
        assert_eq!(
            row(ImportState::Finished, 96, 96, 0),
            (format!("96 files · {size}"), None)
        );
        assert_eq!(
            row(ImportState::Finished, 310, 307, 3),
            (
                format!("307 of 310 files · {size}"),
                Some("3 files were not copied".to_owned())
            )
        );
        assert_eq!(
            row(ImportState::Interrupted, 212, 140, 0),
            ("stopped: 140 of 212 files".to_owned(), None)
        );
    }

    /// A card is told by its UUID and its label: another one of the same
    /// name does not count (D51).
    #[test]
    fn another_card_of_the_same_label_is_not_that_of_the_import() {
        let import = listing(ImportState::Interrupted, 8, 1, 0);
        assert!(is_its_card(&import, Some("1234-ABCD"), "LUMIX"));
        assert!(!is_its_card(&import, Some("5678-EF01"), "LUMIX"));
        assert!(!is_its_card(&import, None, "LUMIX"));
        assert!(!is_its_card(&import, Some("1234-ABCD"), "EOS"));
        let folder = ImportListing {
            card: false,
            ..import
        };
        assert!(!is_its_card(&folder, Some("1234-ABCD"), "LUMIX"));
    }

    #[test]
    fn an_iphone_renamed_since_is_still_that_of_the_import() {
        let udid = "00008110-0011AA22BB33C44D";
        let import = ImportListing {
            source_uuid: Some(udid.to_owned()),
            ..listing(ImportState::Interrupted, 8, 1, 0)
        };
        assert!(is_its_card(&import, Some(udid), "iPhone (Ala)"));
        let other = "00008110-0011AA22BB33C44E";
        assert!(!is_its_card(&import, Some(other), "LUMIX"));
    }

    #[test]
    fn without_its_source_an_import_says_what_it_waits_for() {
        assert_eq!(
            absent_text((true, false), "LUMIX", false),
            "Insert card LUMIX to finish the import."
        );
        assert_eq!(
            absent_text((true, false), "LUMIX", true),
            "Insert card LUMIX to try again."
        );
        assert_eq!(
            absent_text((true, true), "iPhone (Ala)", false),
            "Connect iPhone (Ala) to finish the import."
        );
        assert_eq!(
            absent_text((true, true), "iPhone (Ala)", true),
            "Connect iPhone (Ala) to try again."
        );
        for try_again in [false, true] {
            assert_eq!(
                absent_text((false, false), "holidays", try_again),
                "Folder “holidays” is not available."
            );
        }
    }

    #[test]
    fn a_folder_is_told_from_a_card_in_the_title_of_a_row() {
        let card = listing(ImportState::Finished, 1, 1, 0);
        assert_eq!(title_text(&card), "LUMIX → /mnt/photos");
        let folder = ImportListing {
            card: false,
            source_label: "holidays".to_owned(),
            ..card
        };
        assert_eq!(title_text(&folder), "Folder “holidays” → /mnt/photos");
    }

    #[test]
    fn the_photos_looked_through_are_counted_with_thousands_apart() {
        assert_eq!(
            [0, 999, 1850, 41_000, 1_234_567].map(grouped),
            [
                "0",
                "999",
                "1\u{202f}850",
                "41\u{202f}000",
                "1\u{202f}234\u{202f}567"
            ]
        );
    }
}
