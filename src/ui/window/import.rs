// SPDX-License-Identifier: GPL-3.0-or-later

//! Where the import panel lives in the window: over the content from the
//! side, and from the bottom in a window of up to 999 sp
//! (docs/makiety/README.md, 02). It has one widget, which moves between the
//! two when the width crosses that line and stays open.

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::glib;

use super::HarvestWindow;
use super::bar::{files_of_selected, selected_files};
use super::shot_list::session_label;
use crate::db::{self, Database};
use crate::import;
use crate::scan::{Kind, MediaFile};
use crate::session_names::NameUsed;
use crate::shots::Shot;
use crate::sources;
use crate::ui::import_panel::{Facts, ImportPanel, SessionFacts};

/// How many of the session names used lately the panel gets: more than it
/// offers, as those that differ only in their day are one there.
const RECENT_NAMES: usize = 30;

impl HarvestWindow {
    pub(super) fn setup_import(&self) {
        let imp = self.imp();
        let _ = imp.import_panel.set(ImportPanel::new());
        self.place_import_panel();
        imp.split_view.connect_collapsed_notify(glib::clone!(
            #[weak(rename_to = window)]
            self,
            move |_| window.place_import_panel()
        ));
        // The sheet of a narrow window closes by itself too, by Escape or a
        // swipe: the focus leaves with it, unless the panel only moves.
        imp.import_sheet.connect_open_notify(glib::clone!(
            #[weak(rename_to = window)]
            self,
            move |sheet| {
                let panel: &gtk::Widget = window.import_panel().upcast_ref();
                if sheet.is_open() || !RootExt::focus(&window).is_some_and(|f| f.is_ancestor(panel))
                {
                    return;
                }
                glib::idle_add_local_once(glib::clone!(
                    #[weak]
                    window,
                    move || {
                        if !window.import_is_open() {
                            window.focus_back_to_shots();
                        }
                    }
                ));
            }
        ));
    }

    pub(super) fn import_panel(&self) -> &ImportPanel {
        self.imp()
            .import_panel
            .get()
            .expect("the panel is made when the window is")
    }

    /// The panel is on screen.
    pub(super) fn import_is_open(&self) -> bool {
        let imp = self.imp();
        imp.import_split.shows_sidebar() || imp.import_sheet.is_open()
    }

    /// Puts the panel where the width of the window wants it.
    fn place_import_panel(&self) {
        let imp = self.imp();
        let open = self.import_is_open();
        let panel = self.import_panel();
        imp.import_split.set_show_sidebar(false);
        imp.import_sheet.set_open(false);
        if imp.split_view.is_collapsed() {
            imp.import_split.set_sidebar(gtk::Widget::NONE);
            imp.import_sheet.set_sheet(Some(panel));
        } else {
            imp.import_sheet.set_sheet(gtk::Widget::NONE);
            imp.import_split.set_sidebar(Some(panel));
        }
        self.show_import_panel(open);
    }

    fn show_import_panel(&self, open: bool) {
        let imp = self.imp();
        if imp.split_view.is_collapsed() {
            imp.import_sheet.set_open(open);
            if open {
                crate::ui::focus_sheet_panel(self.import_panel().upcast_ref());
            }
        } else {
            imp.import_split.set_show_sidebar(open);
        }
    }

    pub(super) fn open_import(&self) {
        if !self.import_is_open() {
            self.import_panel().reset_after();
            self.imp().recent_names.take();
        }
        self.update_import();
        self.show_import_panel(true);
    }

    pub(super) fn close_import(&self) {
        let panel: &gtk::Widget = self.import_panel().upcast_ref();
        let had_focus = RootExt::focus(self).is_some_and(|f| f.is_ancestor(panel));
        self.show_import_panel(false);
        // The focus left with the panel.
        if had_focus {
            self.focus_back_to_shots();
        }
    }

    /// Gives the panel the selection as it is now.
    pub(super) fn update_import(&self) {
        if let Some(facts) = self.import_facts() {
            self.import_panel().show_facts(facts);
        }
    }

    fn import_facts(&self) -> Option<Facts> {
        let list = self.shown_list()?;
        let selection = list.selection();
        let shots = list.shots();
        let is_selected = |i: &usize| selection.is_selected(*i);
        let key_of = |shot: usize| shots[shot].main.path.to_string_lossy().into_owned();

        let panel = self.import_panel();
        let own_videos = panel.video_pattern_text().is_some();
        let mut sessions = Vec::new();
        // The first file; a photo, when the videos have a pattern of their
        // own: the field is that of the photos.
        let mut sample: Option<(MediaFile, String)> = None;
        for session in 0..list.session_count() {
            let Some(range) = list.session_range(session) else {
                continue;
            };
            let Some(first) = range.clone().find(is_selected) else {
                continue;
            };
            let key = key_of(range.start);
            let chosen: Vec<_> = range
                .filter(is_selected)
                .map(|i| shots[i].clone())
                .collect();
            let is_video = |shot: &Shot| shot.main.kind == Kind::Video;
            sessions.push(SessionFacts {
                key: key.clone(),
                title: session_label(&chosen),
                day: (chosen.first())
                    .and_then(|shot| shot.main.taken.as_ref())
                    .map(|taken| taken.time.clone()),
                photos: !chosen.iter().all(is_video),
                videos: chosen.iter().any(is_video),
            });
            let photo = chosen.iter().find(|shot| own_videos && !is_video(shot));
            let video_so_far = sample.as_ref().is_some_and(|(f, _)| f.kind == Kind::Video);
            if sample.is_none() || (video_so_far && photo.is_some()) {
                let file = photo.map_or(&shots[first].main, |shot| &shot.main);
                sample = Some((file.clone(), key));
            }
        }
        let (files, size) = selected_files(shots, &selection);
        Some(Facts {
            card: self.shows_card(),
            phone: self.shown_source().is_some_and(|source| source.is_phone()),
            files,
            size,
            free: self.imp().destination_free.get(),
            folder: sources::display_path(&self.destination(), &glib::home_dir()),
            sessions,
            sample,
            speed: self.earlier_speed(self.shown_source_uuid().as_deref()),
            recent_names: self.recent_names(),
            empty_files: import::empty_files(files_of_selected(shots, &selection)),
            badly_named: import::badly_named_files(files_of_selected(shots, &selection)),
        })
    }

    /// The names of the latest sessions. They are read from all the files
    /// ever imported, so not at each change of the selection: once while
    /// the panel is open, and again after an import.
    fn recent_names(&self) -> Vec<NameUsed> {
        let kept = self.imp().recent_names.borrow().clone();
        kept.unwrap_or_else(|| {
            let names = self
                .read_database("the recent sessions", |database| {
                    database.recent_sessions(RECENT_NAMES)
                })
                .unwrap_or_default();
            self.imp().recent_names.replace(Some(names.clone()));
            names
        })
    }

    /// How fast earlier imports of the source `uuid` went.
    pub(super) fn earlier_speed(&self, uuid: Option<&str>) -> Option<u64> {
        self.with_database(|database| database.recent_speed(uuid))
            .and_then(|speed| {
                speed
                    .inspect_err(|e| {
                        glib::g_warning!("harvest", "cannot read earlier imports: {e}");
                    })
                    .ok()
                    .flatten()
            })
    }

    /// The source shown is a card.
    fn shows_card(&self) -> bool {
        self.shown_source().is_some_and(|source| source.is_card())
    }

    /// The UUID of the card shown.
    fn shown_source_uuid(&self) -> Option<String> {
        self.shown_source().and_then(|source| source.uuid())
    }

    /// Runs `f` on the database of the window, opened at first use.
    pub(super) fn with_database<T>(&self, f: impl FnOnce(&mut Database) -> T) -> Option<T> {
        self.try_database(f)
            .inspect_err(|e| glib::g_warning!("harvest", "cannot open the database: {e}"))
            .ok()
    }

    /// What `f` does with the database, opened if it is not yet; or why it
    /// cannot be opened.
    pub(super) fn try_database<T>(
        &self,
        f: impl FnOnce(&mut Database) -> T,
    ) -> Result<T, db::DbError> {
        let mut slot = self.imp().database.borrow_mut();
        let database = match &mut *slot {
            Some(database) => database,
            none => none.insert(Database::open(&db::default_path())?),
        };
        Ok(f(database))
    }

    /// The database is opened again when it is used next (debug builds,
    /// for the tour).
    #[cfg(debug_assertions)]
    pub(crate) fn forget_database(&self) {
        self.imp().database.take();
    }

    /// What `f` reads from the database, or `None` with a warning that
    /// `what` cannot be read.
    pub(super) fn read_database<T>(
        &self,
        what: &str,
        f: impl FnOnce(&mut Database) -> Result<T, db::DbError>,
    ) -> Option<T> {
        self.with_database(f)?
            .inspect_err(|e| glib::g_warning!("harvest", "cannot read {what}: {e}"))
            .ok()
    }

    /// The same for what the user asked for: a toast says why not.
    pub(super) fn read_database_or_tell<T>(
        &self,
        f: impl FnOnce(&mut Database) -> Result<T, db::DbError>,
    ) -> Option<T> {
        let read = self.try_database(f).and_then(|read| read);
        read.inspect_err(|e| {
            glib::g_warning!("harvest", "cannot read the Log: {e}");
            self.toast(&super::journal::cannot_read_text(e));
        })
        .ok()
    }

    /// The tokens of a pattern, with what each stands for.
    pub(super) fn show_pattern_tokens(&self) {
        crate::ui::path_preview::show_tokens(self, false);
    }
}
