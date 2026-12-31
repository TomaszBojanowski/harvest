// SPDX-License-Identifier: GPL-3.0-or-later

//! The content of the Import view: the files of the source shown, as a
//! scan reads them (PLAN.md 4.2), or the empty state.
//!
//! A source is scanned the first time it is shown, on a thread of its own;
//! what it found stays until the source goes away, or a folder or an iPhone
//! is refreshed. The shots are shown in sessions (`shot_list.rs`): a tile a
//! shot, a JPEG and its RAW file together (D14).

use std::io;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::{gettext, ngettext};
use gtk::{gio, glib};

use super::HarvestWindow;
use super::clock::{clock_text, seconds_clock_text, taken_text, tile_clock_text};
use super::shot_list::{Listing, ShotList, sessions_text};
use super::sidebar::icon_name;
use crate::config::app_name;
use crate::db::{self, FileRecord};
use crate::import;
use crate::on_disk;
use crate::portal;
use crate::scan::{self, Contents, DateSource, Event, Kind, MediaFile};
use crate::shots::{self, Known, Lacks, Shot};
use crate::sources::{self, Source};
use crate::thumbs::ThumbKey;
use crate::ui::large_preview::Shown;
use crate::ui::system_said;
use crate::ui::thumbnails::ThumbnailLoader;
use crate::ui::tile::TileContent;
use crate::ui::{count, shift_text};

/// What is known of the files of a source.
pub(crate) enum Scan {
    Running {
        id: u64,
        _stop: Stop,
        done: usize,
        /// Known once the folders have been listed.
        total: Option<usize>,
        /// The shots before a refresh, whose selection carries over.
        previous: Option<Rc<ShotList>>,
        /// The photos on disk were looked through meanwhile: its shots are
        /// looked for among them again once it is done.
        recognize: bool,
    },
    Done {
        contents: Contents,
        list: Rc<ShotList>,
    },
    Failed(io::Error),
}

/// Stops its scan when dropped: when the source goes away, or once the
/// scan is done.
pub(crate) struct Stop(Arc<AtomicBool>);

impl Drop for Stop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

impl HarvestWindow {
    pub(super) fn setup_content(&self) {
        let imp = self.imp();
        let cache = crate::ui::thumbnails::cache_root();
        crate::thumbs::remove_unused_in_background(&cache);
        let loader = ThumbnailLoader::new(&cache);
        loader.set_viewport(&imp.list_scroll);
        self.setup_shot_list(&loader);
        let _ = imp.thumbnails.set(loader);
    }

    /// Reads the folder or iPhone shown again (`win.refresh`).
    pub(super) fn refresh(&self) {
        let imp = self.imp();
        let current = imp.current.borrow().clone();
        let mut list = imp.sources.borrow_mut();
        let Some(index) = list
            .iter()
            .position(|e| Some(&e.item) == current.as_ref() && e.source.may_change())
        else {
            return;
        };
        // Dropping the scan stops it if it still runs; the selection of
        // the shots goes on to the new one.
        let previous = match list[index].scan.take() {
            Some(Scan::Done { list, .. }) => Some(list),
            Some(Scan::Running { previous, .. }) => previous,
            _ => None,
        };
        drop(list);
        if let Some(loader) = imp.thumbnails.get() {
            loader.clear_failures();
        }
        self.drag_cancel();
        self.start_scan(index, previous);
        self.update_content();
    }

    /// Shows the files of the source of the selected item, scanning it
    /// first, or the empty state. The window is named after the source on
    /// the Import view only.
    pub(super) fn update_content(&self) {
        self.show_content();
        self.update_large();
        self.update_side();
        self.update_bar();
        self.update_eject();
    }

    fn show_content(&self) {
        let imp = self.imp();
        self.action_set_enabled(
            "win.refresh",
            self.shows_what_may_change() && !self.import_is_running(),
        );
        let journal = self.update_journal_header();
        if imp.view_stack.visible_child_name().as_deref() != Some("import") {
            let renaming = self
                .shows_view("rename")
                .then(|| imp.rename_page.title())
                .flatten();
            let title = journal.as_deref().or(renaming.as_deref());
            imp.window_title.set_title(title.unwrap_or(app_name()));
            imp.window_title.set_subtitle("");
            return;
        }
        if !imp.ready.get() {
            return;
        }
        let index = imp
            .current
            .borrow()
            .as_ref()
            .and_then(|item| imp.sources.borrow().iter().position(|e| e.item == *item));
        if self.shows_job(index) {
            return;
        }
        let Some(index) = index else {
            let camera = self.is_told_of_camera();
            let page = if camera { "camera" } else { "empty" };
            imp.source_stack.set_visible_child_name(page);
            imp.window_title.set_title(app_name());
            imp.window_title.set_subtitle("");
            return;
        };
        self.forget_camera();
        let ejecting = self.is_ejecting(&imp.sources.borrow()[index].source.path);
        if imp.sources.borrow()[index].scan.is_none() {
            if ejecting {
                imp.scanning_page
                    .set_title(&reading_title(&imp.sources.borrow()[index].source));
                imp.scanning_page.set_description(None);
                imp.source_stack.set_visible_child_name("scanning");
                imp.window_title.set_subtitle("");
                return;
            }
            self.start_scan(index, None);
        }

        let list = imp.sources.borrow();
        let entry = &list[index];
        imp.window_title.set_title(&entry.source.name);
        let mut subtitle = String::new();
        match entry.scan.as_ref().expect("started above") {
            Scan::Running { done, total, .. } => {
                imp.scanning_page.set_title(&reading_title(&entry.source));
                imp.scanning_page
                    .set_description(total.map(|t| progress_text(*done, t)).as_deref());
                imp.source_stack.set_visible_child_name("scanning");
            }
            Scan::Done { contents, .. } if contents.files.is_empty() => {
                imp.nothing_page
                    .set_icon_name(Some(icon_name(&entry.source)));
                let note = note_text(contents);
                imp.nothing_page.set_description(
                    (!note.is_empty())
                        .then(|| glib::markup_escape_text(&note))
                        .as_deref(),
                );
                imp.source_stack.set_visible_child_name("nothing");
            }
            // All of them are hidden.
            Scan::Done { contents, list } if list.shots().is_empty() => {
                let hidden = gettext("Already imported photos and videos are hidden.");
                let text = joined([hidden, note_text(contents)]);
                imp.all_imported_page
                    .set_description(Some(&glib::markup_escape_text(&text)));
                imp.source_stack.set_visible_child_name("all-imported");
            }
            Scan::Done { contents, list } => {
                self.show_shots(list);
                let left_out = note_text(contents);
                let note = joined([hidden_text(list.hidden()), left_out.clone()]);
                imp.scan_note.set_label(&note);
                imp.scan_note.set_visible(!note.is_empty());
                imp.scan_note.set_tooltip_text(
                    (!left_out.is_empty())
                        .then(|| note_details(contents))
                        .as_deref(),
                );
                subtitle = summary_text(list);
                self.show_auto_import(&entry.source.path);
                imp.source_stack.set_visible_child_name("files");
            }
            Scan::Failed(e) => {
                let (title, description) = failure_texts(&entry.source, e);
                imp.failed_page.set_title(&title);
                imp.failed_page
                    .set_description(Some(&glib::markup_escape_text(&description)));
                imp.source_stack.set_visible_child_name("failed");
            }
        }
        imp.window_title.set_subtitle(&subtitle);
    }

    pub(super) fn start_scan(&self, index: usize, previous: Option<Rc<ShotList>>) {
        let imp = self.imp();
        let id = imp.next_scan.get();
        imp.next_scan.set(id + 1);
        let stop = Arc::new(AtomicBool::new(false));
        let root = imp.sources.borrow()[index].source.scan_root();
        let events = scan::start(root, Some(db::default_path()), stop.clone());
        imp.sources.borrow_mut()[index].scan = Some(Scan::Running {
            id,
            _stop: Stop(stop),
            done: 0,
            total: None,
            previous,
            recognize: false,
        });
        // Weak, so that a scan does not keep the window.
        let window = self.downgrade();
        #[cfg(debug_assertions)]
        let working = self.working("scanning a source");
        glib::spawn_future_local(async move {
            #[cfg(debug_assertions)]
            let _working = working;
            while let Ok(event) = events.recv().await {
                let Some(window) = window.upgrade() else {
                    break;
                };
                window.scan_event(id, event);
            }
        });
    }

    /// The photos on disk were looked through since scan `id` started, or
    /// since this was asked last.
    fn takes_recognizing(&self, id: u64) -> bool {
        let mut sources = self.imp().sources.borrow_mut();
        sources
            .iter_mut()
            .find_map(|entry| match &mut entry.scan {
                Some(Scan::Running {
                    id: i, recognize, ..
                }) if *i == id => Some(std::mem::take(recognize)),
                _ => None,
            })
            .unwrap_or(false)
    }

    /// The files scan `id` found are looked for among the photos on disk
    /// again, on another thread (D46); the scan ends after that.
    fn recognize_scanned(&self, id: u64, mut contents: Contents) {
        let window = self.downgrade();
        #[cfg(debug_assertions)]
        let working = self.working("recognizing the shots of a scan again");
        glib::spawn_future_local(async move {
            #[cfg(debug_assertions)]
            let _working = working;
            let recognized = gio::spawn_blocking(move || {
                let never = AtomicBool::new(false);
                let found = db::Database::open(&db::default_path()).and_then(|database| {
                    on_disk::recognize(&database, &mut contents.files, &never)
                });
                (contents, found)
            })
            .await;
            let Some(window) = window.upgrade() else {
                return;
            };
            let finished = match recognized {
                Ok((contents, found)) => {
                    if let Err(e) = found {
                        glib::g_warning!("harvest", "cannot tell the shots imported: {e}");
                    }
                    Ok(contents)
                }
                Err(_) => Err(io::Error::other("cannot tell the shots imported")),
            };
            window.scan_event(id, Event::Finished(finished));
        });
    }

    /// An event of scan `id`; the scan may be gone with its source.
    fn scan_event(&self, id: u64, event: Event) {
        let event = match event {
            Event::Finished(Ok(contents)) if self.takes_recognizing(id) => {
                self.recognize_scanned(id, contents);
                return;
            }
            event => event,
        };
        let imp = self.imp();
        let (shown, read, over) = {
            let mut list = imp.sources.borrow_mut();
            let Some(entry) = list
                .iter_mut()
                .find(|e| matches!(e.scan, Some(Scan::Running { id: i, .. }) if i == id))
            else {
                return;
            };
            match event {
                Event::Progress { done, total } => {
                    if let Some(Scan::Running {
                        done: d, total: t, ..
                    }) = &mut entry.scan
                    {
                        *d = done;
                        *t = Some(total);
                    }
                }
                Event::Finished(Ok(mut contents)) => {
                    self.clock_shifts().correct_source(&mut contents.files);
                    let previous = match entry.scan.take() {
                        Some(Scan::Running { previous, .. }) => previous,
                        _ => None,
                    };
                    let shots = shots::shots(&contents.files, self.imports_raw());
                    let list = ShotList::new(shots, self.listing(), previous.as_deref());
                    let list = Rc::new(list);
                    #[cfg(debug_assertions)]
                    if let Some(limit) = crate::application::debug::import_limit() {
                        list.limit_selection(limit);
                    }
                    entry.scan = Some(Scan::Done { contents, list });
                }
                Event::Finished(Err(e)) => {
                    glib::g_warning!(
                        "harvest",
                        "cannot scan {}: {e}",
                        entry.source.scan_root().display()
                    );
                    entry.scan = Some(Scan::Failed(e));
                }
            }
            (
                imp.current.borrow().as_ref() == Some(&entry.item),
                matches!(entry.scan, Some(Scan::Done { .. })),
                !matches!(entry.scan, Some(Scan::Running { .. })),
            )
        };
        if shown {
            self.update_content();
        }
        // A card that waited to be read is imported by itself, or cannot be.
        if over {
            self.import_next();
        }
        if read && shown {
            self.offer_resume();
        }
    }

    /// The files of the source at `root` that an import verified, at their
    /// copies under `destination`, count as on disk at once, without a scan
    /// of the source: their shots imported now are cleared, as a scan would
    /// leave them (D46). The rest keep their selection; a file that failed
    /// stays as it was.
    pub(super) fn mark_imported(&self, root: &Path, destination: &Path, records: &[FileRecord]) {
        let imp = self.imp();
        let mut sources = imp.sources.borrow_mut();
        let Some(Some(Scan::Done { contents, list })) = sources
            .iter_mut()
            .find(|e| e.source.path == root)
            .map(|e| &mut e.scan)
        else {
            return;
        };
        let noted = import::note_copies(&mut contents.files, root, destination, records);
        if noted.is_empty() {
            return;
        }
        let shots = shots::shots(&contents.files, self.imports_raw());
        let marked = ShotList::new(shots, self.listing(), Some(list));
        {
            let mut selection = marked.selection_mut();
            for (index, shot) in marked.shots().iter().enumerate() {
                let now = std::iter::once(&shot.main)
                    .chain(shot.raw.as_ref())
                    .chain(shot.live.as_ref())
                    .any(|file| noted.contains(&file.path));
                if now && shot.imported() {
                    selection.set(index, false);
                }
            }
        }
        *list = Rc::new(marked);
    }

    /// The photos on disk have been looked through: the files of each source
    /// scanned are recognized again, on another thread (D46), those of a
    /// source still scanned once it has been. During an import that waits
    /// for its end.
    pub(super) fn recognize_again(&self) {
        for entry in self.imp().sources.borrow_mut().iter_mut() {
            if let Some(Scan::Running { recognize, .. }) = &mut entry.scan {
                *recognize = true;
            }
        }
        if self.import_is_running() {
            self.imp().recognize_later.set(true);
            return;
        }
        let (lists, files): (Vec<Rc<ShotList>>, Vec<Vec<MediaFile>>) = self
            .imp()
            .sources
            .borrow()
            .iter()
            .filter_map(|e| match &e.scan {
                Some(Scan::Done { contents, list }) => Some((list.clone(), contents.files.clone())),
                _ => None,
            })
            .unzip();
        if lists.is_empty() {
            return;
        }
        let window = self.downgrade();
        #[cfg(debug_assertions)]
        let working = self.working("recognizing the shots again");
        glib::spawn_future_local(async move {
            #[cfg(debug_assertions)]
            let _working = working;
            let recognized = gio::spawn_blocking(move || {
                let database = db::Database::open(&db::default_path())?;
                let never = AtomicBool::new(false);
                files
                    .into_iter()
                    .map(|mut files| {
                        on_disk::recognize(&database, &mut files, &never)?;
                        Ok(files)
                    })
                    .collect::<Result<Vec<_>, db::DbError>>()
            })
            .await;
            let Some(window) = window.upgrade() else {
                return;
            };
            match recognized {
                Ok(Ok(files)) => window.recognized_again(&lists, files),
                Ok(Err(e)) => glib::g_warning!("harvest", "cannot tell the shots imported: {e}"),
                Err(_) => glib::g_warning!("harvest", "cannot tell the shots imported"),
            }
        });
    }

    /// Each list of `lists` still shown for its source gets the files
    /// recognized again: their marks always, the selection at first only
    /// while the user changed nothing in it (D46). An import started
    /// meanwhile leaves them as they are until it ends.
    fn recognized_again(&self, lists: &[Rc<ShotList>], files: Vec<Vec<MediaFile>>) {
        if self.import_is_running() {
            self.imp().recognize_later.set(true);
            return;
        }
        for (old, files) in lists.iter().zip(files) {
            self.make_again(old, Some(files));
        }
        self.update_content();
    }

    /// The shots of every source scanned are made again after a change of a
    /// setting, with their selection kept as when they are recognized again
    /// (D46); those of a source being imported once its import ends.
    pub(super) fn list_again(&self) {
        let importing = (self.job_source())
            .filter(|_| self.import_is_running())
            .map(|(source, _)| source);
        if importing.is_some() {
            self.imp().recognize_later.set(true);
        }
        let lists: Vec<Rc<ShotList>> = (self.imp().sources.borrow().iter())
            .filter(|e| importing.as_ref() != Some(&e.source.path))
            .filter_map(|e| match &e.scan {
                Some(Scan::Done { list, .. }) => Some(list.clone()),
                _ => None,
            })
            .collect();
        for old in &lists {
            self.make_again(old, None);
        }
        self.update_content();
    }

    /// How the preferences and the menu of the bar have the shots listed.
    pub(super) fn listing(&self) -> Listing {
        Listing {
            pause: self.session_break(),
            hide_imported: self.hides_imported(),
        }
    }

    /// Puts the shots of `old`, if a source still has it, made again in its
    /// place: from `files`, or from those the source has.
    fn make_again(&self, old: &Rc<ShotList>, files: Option<Vec<MediaFile>>) {
        let is_shown = self.shown_list().is_some_and(|s| Rc::ptr_eq(&s, old));
        // A drag goes on with the selection as it is now.
        if is_shown {
            self.drag_end();
        }
        let new = {
            let mut sources = self.imp().sources.borrow_mut();
            let Some(Some(Scan::Done { contents, list })) =
                sources.iter_mut().map(|e| &mut e.scan).find(
                    |scan| matches!(scan, Some(Scan::Done { list, .. }) if Rc::ptr_eq(list, old)),
                )
            else {
                return;
            };
            if let Some(files) = files {
                contents.files = files;
            }
            self.clock_shifts().correct_source(&mut contents.files);
            let shots = shots::shots(&contents.files, self.imports_raw());
            let new = Rc::new(ShotList::again(shots, self.listing(), old));
            *list = new.clone();
            new
        };
        if is_shown {
            self.show_again(old, &new);
        }
    }

    /// Scrolls the list to `fraction` of its height (debug builds).
    #[cfg(debug_assertions)]
    pub(crate) fn scroll_files(&self, fraction: f64) {
        self.leave_start();
        let adjustment = self.imp().list_scroll.vadjustment();
        let range = adjustment.upper() - adjustment.page_size();
        adjustment.set_value(adjustment.lower() + range * fraction.clamp(0.0, 1.0));
    }

    /// The cameras of the files of the source shown, the hidden ones too.
    pub(super) fn shown_cameras(&self) -> Vec<String> {
        let current = self.imp().current.borrow().clone();
        let sources = self.imp().sources.borrow();
        let entry = sources.iter().find(|e| Some(&e.item) == current.as_ref());
        match entry.and_then(|entry| entry.scan.as_ref()) {
            Some(Scan::Done { contents, .. }) => {
                (contents.files.iter().filter_map(|f| f.camera.clone())).collect()
            }
            _ => Vec::new(),
        }
    }

    /// The Import view shows a folder chosen by the user, or an iPhone.
    fn shows_what_may_change(&self) -> bool {
        self.shows_view("import")
            && self
                .shown_source()
                .is_some_and(|source| source.may_change())
    }
}

pub(super) fn tile_content(index: usize, shot: &Shot) -> TileContent {
    let main = &shot.main;
    let taken = main.taken.as_ref();
    // A Live Photo of an iPhone as Apple marks it (D97).
    let pair = match (&shot.raw, &shot.live) {
        (Some(_), _) => Some("RAW+JPG"),
        (None, Some(_)) => Some("LIVE"),
        (None, None) => None,
    };
    let badge = match (main.kind, pair) {
        (Kind::Video, _) => Some(video_badge(main)),
        (_, Some(pair)) => Some(pair.to_owned()),
        (Kind::Raw, None) => Some("RAW".to_owned()),
        _ => None,
    };
    let mut tooltip = main.name.clone();
    for other in shot.raw.iter().chain(&shot.live) {
        tooltip.push('\n');
        tooltip.push_str(&other.name);
    }
    tooltip.push('\n');
    tooltip.push_str(&detail_text(main));
    let mut accessible = accessible_text(main, pair);
    if let Some(shift) = taken.and_then(|t| t.shift.as_ref()) {
        let shifted = shift_text(&shift.camera, shift.by);
        tooltip.push('\n');
        tooltip.push_str(&shifted);
        accessible.push_str(", ");
        accessible.push_str(&shifted);
    }
    let known = shot.known();
    let hint = known_text(&known, &glib::home_dir());
    if let Some(hint) = &hint {
        tooltip.push('\n');
        tooltip.push_str(hint);
        accessible.push_str(", ");
        accessible.push_str(hint);
    }
    if shot.loses_raw() {
        // Translators: on a RAW+JPEG pair whose RAW file the preferences
        // leave on the card.
        let hint = gettext("The RAW file will not be imported");
        tooltip.push('\n');
        tooltip.push_str(&hint);
        accessible.push_str(", ");
        accessible.push_str(&hint);
    }
    TileContent {
        shot: index,
        key: key_of(main),
        video: main.kind == Kind::Video,
        time: taken.map(|t| tile_clock_text(&t.time)),
        modified: taken.is_some_and(|t| t.source == DateSource::Modified),
        badge,
        tooltip,
        accessible,
        marked: hint.is_some(),
        imported: matches!(known, Known::Imported(_)),
    }
}

/// What the dialog with a shot large says of it.
pub(super) fn large_content(index: usize, shot: &Shot) -> Shown {
    let main = &shot.main;
    let name = main.path.file_name().unwrap_or_default();
    Shown {
        key: key_of(main),
        name: name.to_string_lossy().into_owned(),
        // As the table of renaming has it (D68).
        detail: detail_with(main, taken_text),
        accessible: tile_content(index, shot).accessible,
        selected: false,
    }
}

/// What a tile says of a shot the photos on disk know (D46), with the path
/// of the copy as people see it; nothing of a new one.
fn known_text(known: &Known, home: &Path) -> Option<String> {
    let path = |copy: &Path| sources::display_path(copy, home);
    let text = match known {
        Known::New => return None,
        // Translators: on a photo or video imported before; {path} is
        // its copy.
        Known::Imported(copy) => gettext("Imported already: {path}").replace("{path}", &path(copy)),
        // Translators: on a photo or video imported before whose copy is
        // not at its place; {path} is where it was.
        Known::Gone(copy) => {
            gettext("Imported before, but the copy {path} is gone").replace("{path}", &path(copy))
        }
        Known::Missing { copy, lacks } => missing_text(*lacks).replace("{path}", &path(copy)),
    };
    Some(text)
}

/// What a tile says of a pair with one file on disk, at `{path}`.
fn missing_text(lacks: Lacks) -> String {
    match lacks {
        // Translators: on a RAW+JPEG pair of which only the JPEG is on
        // disk, at {path}; the import adds the RAW file.
        Lacks::Raw => gettext("RAW missing, only {path} is on disk"),
        // Translators: on a RAW+JPEG pair of which only the RAW file is on
        // disk, at {path}; the import adds the JPEG.
        Lacks::Jpeg => gettext("JPG missing, only {path} is on disk"),
        // Translators: on a Live Photo of an iPhone of which only the
        // photo is on disk, at {path}; the import adds its video.
        Lacks::Video => gettext("Video missing, only {path} is on disk"),
        // Translators: on a Live Photo of an iPhone of which only the
        // video is on disk, at {path}; the import adds its photo.
        Lacks::Photo => gettext("Photo missing, only {path} is on disk"),
    }
}

/// What a screen reader says of a tile: “P1034126.JPG, 10:08, photo
/// RAW+JPG”, “P1034127.MP4, 10:09, video 0:42”, “P1034128.JPG, ~10:08,
/// time from the file date, photo”; the time as GNOME shows it (D32). The
/// pair is said as the tile marks it, RAW+JPG or LIVE.
fn accessible_text(file: &MediaFile, pair: Option<&str>) -> String {
    let name = file
        .path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut parts = vec![name];
    if let Some(taken) = &file.taken {
        let time = clock_text(&taken.time);
        if taken.source == DateSource::Modified {
            parts.push(format!("~{time}"));
            // Translators: said of a time that is the time the file was
            // modified, as the photo or video has no time of its own.
            parts.push(gettext("time from the file date"));
        } else {
            parts.push(time);
        }
    }
    // Translators: the kind of a shot, said after its name and time.
    let photo = gettext("photo");
    let kind = match file.kind {
        Kind::Video => {
            // Translators: the kind of a shot, said after its name and time.
            let video = gettext("video");
            match file.duration {
                Some(seconds) => format!("{video} {}", duration_text(seconds)),
                None => video,
            }
        }
        Kind::Raw => format!("{photo} RAW"),
        Kind::Photo if let Some(pair) = pair => format!("{photo} {pair}"),
        Kind::Photo => photo,
    };
    parts.push(kind);
    parts.join(", ")
}

pub(super) fn key_of(file: &MediaFile) -> ThumbKey {
    ThumbKey {
        path: file.path.clone(),
        size: file.size,
        mtime_ns: file.mtime_ns,
    }
}

/// “▶ 0:42”: a video, and how long it is (D83); “MP4” when it does not say.
fn video_badge(file: &MediaFile) -> String {
    let extension = || {
        file.path
            .extension()
            .map(|e| e.to_string_lossy().to_uppercase())
            .unwrap_or_default()
    };
    (file.duration).map_or_else(extension, |seconds| {
        format!("\u{25B6} {}", duration_text(seconds))
    })
}

/// `0:42`, `12:05`, `1:02:03`, with the colon of the language.
fn duration_text(seconds: f64) -> String {
    let total = seconds.round() as u64;
    let (h, m, s) = (total / 3600, total / 60 % 60, total % 60);
    let text = if h > 0 {
        // Translators: how long a video is, in hours, minutes and seconds,
        // the last two with two digits.
        gettext("{hours}:{minutes}:{seconds}").replace("{hours}", &h.to_string())
    } else {
        // Translators: how long a video is, in minutes and seconds, the
        // seconds with two digits.
        gettext("{minutes}:{seconds}")
    };
    let minutes = if h > 0 {
        format!("{m:02}")
    } else {
        m.to_string()
    };
    text.replace("{minutes}", &minutes)
        .replace("{seconds}", &format!("{s:02}"))
}

fn reading_title(source: &Source) -> String {
    if source.is_phone() {
        gettext("Reading iPhone…")
    } else if source.is_card() {
        gettext("Reading Card…")
    } else {
        gettext("Reading Folder…")
    }
}

fn progress_text(done: usize, total: usize) -> String {
    ngettext(
        // Translators: the photos and videos whose time has been read so far.
        "{done} of {total} file",
        "{done} of {total} files",
        count(total),
    )
    .replace("{done}", &done.to_string())
    .replace("{total}", &total.to_string())
}

/// “2026-10-07 20:03:04 · 8.4 MB”, with the time marked when it is
/// only the time the file was modified (PLAN.md 4.4).
fn detail_text(file: &MediaFile) -> String {
    // “2026-10-25 09:05:12”, the time as GNOME shows it (D32).
    detail_with(file, |t| {
        format!(
            "{:04}-{:02}-{:02} {}",
            t.year,
            t.month,
            t.day,
            seconds_clock_text(t)
        )
    })
}

/// The same with the time as `when` gives it.
fn detail_with(file: &MediaFile, when: impl Fn(&crate::dates::LocalTime) -> String) -> String {
    let time = match &file.taken {
        Some(taken) if taken.source == DateSource::Modified => {
            // Translators: the file has no time it was taken, only the
            // time it was modified.
            gettext("Modified {time}").replace("{time}", &when(&taken.time))
        }
        Some(taken) => when(&taken.time),
        None => gettext("No date"),
    };
    format!("{time} · {}", glib::format_size(file.size))
}

/// “590 photos (53 with RAW), 10 videos · 3 sessions · 9.0 GB”, for the
/// subtitle of the window: the shots (D29), the size of all their files.
fn summary_text(list: &ShotList) -> String {
    let files = (list.shots().iter()).flat_map(|shot| {
        std::iter::once(&shot.main)
            .chain(&shot.raw)
            .chain(&shot.live)
    });
    let size: u64 = files.map(|f| f.size).sum();
    format!(
        "{} · {} · {}",
        shots_text(list.shots()),
        sessions_text(list.session_count()),
        glib::format_size(size)
    )
}

/// “590 photos (53 with RAW), 10 videos”: the shots, not the files (D29);
/// a RAW file with or without its JPEG is a photo with RAW.
pub(super) fn shots_text(shots: &[Shot]) -> String {
    let with_raw = shots
        .iter()
        .filter(|s| s.raw.is_some() || s.main.kind == Kind::Raw)
        .count();
    counted_text(shots, with_raw)
}

/// “590 photos, 10 videos”, for the header of a session (D83).
pub(super) fn short_shots_text(shots: &[Shot]) -> String {
    counted_text(shots, 0)
}

fn counted_text(shots: &[Shot], with_raw: usize) -> String {
    let videos = shots.iter().filter(|s| s.main.kind == Kind::Video).count();
    let photos = shots.len() - videos;
    let mut parts = Vec::new();
    if photos > 0 {
        let mut text =
            ngettext("{n} photo", "{n} photos", count(photos)).replace("{n}", &photos.to_string());
        if with_raw > 0 {
            text.push(' ');
            text.push_str(
                &ngettext(
                    // Translators: after the number of photos, how many of
                    // them have a RAW file.
                    "({n} with RAW)",
                    "({n} with RAW)",
                    count(with_raw),
                )
                .replace("{n}", &with_raw.to_string()),
            );
        }
        parts.push(text);
    }
    if videos > 0 {
        parts.push(
            ngettext("{n} video", "{n} videos", count(videos)).replace("{n}", &videos.to_string()),
        );
    }
    parts.join(", ")
}

/// How many shots imported already are hidden, under the list (D85).
fn hidden_text(hidden: usize) -> String {
    if hidden == 0 {
        return String::new();
    }
    ngettext(
        // Translators: under the photos and videos of a card, when those
        // imported before are hidden.
        "{n} already imported photo or video is hidden.",
        "{n} already imported photos and videos are hidden.",
        count(hidden),
    )
    .replace("{n}", &hidden.to_string())
}

/// The sentences there are, one after another.
fn joined(sentences: [String; 2]) -> String {
    let there: Vec<String> = (sentences.into_iter()).filter(|s| !s.is_empty()).collect();
    there.join(" ")
}

/// What the scan left out, so that nothing goes unnoticed (PLAN.md 1.2).
fn note_text(contents: &Contents) -> String {
    let mut sentences = Vec::new();
    let others = contents.others.len();
    if others > 0 {
        sentences.push(
            ngettext(
                "{n} file is neither a photo nor a video.",
                "{n} files are neither photos nor videos.",
                count(others),
            )
            .replace("{n}", &others.to_string()),
        );
    }
    let unreadable = contents.unreadable.len();
    if unreadable > 0 {
        sentences.push(
            ngettext(
                "{n} file or folder cannot be read.",
                "{n} files or folders cannot be read.",
                count(unreadable),
            )
            .replace("{n}", &unreadable.to_string()),
        );
    }
    sentences.join(" ")
}

/// The paths behind [`note_text`], for its tooltip.
fn note_details(contents: &Contents) -> String {
    const SHOWN: usize = 20;
    let mut lines: Vec<String> = contents
        .unreadable
        .iter()
        .map(|(path, why)| format!("{}: {why}", portal::host_path(path).display()))
        .chain(
            contents
                .others
                .iter()
                .map(|p| portal::host_path(p).display().to_string()),
        )
        .take(SHOWN + 1)
        .collect();
    if lines.len() > SHOWN {
        lines.truncate(SHOWN);
        lines.push("…".into());
    }
    lines.join("\n")
}

fn failure_texts(source: &Source, error: &io::Error) -> (String, String) {
    if !source.is_card() && error.kind() == io::ErrorKind::NotFound {
        return (
            gettext("Folder Not Found"),
            gettext("It may be on a disk that is not connected."),
        );
    }
    let title = if source.is_phone() {
        gettext("Cannot Read iPhone")
    } else if source.is_card() {
        gettext("Cannot Read Card")
    } else {
        gettext("Cannot Read Folder")
    };
    (title, system_said(error))
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::on_disk::OnDisk;

    /// The hint of a tile is in its tooltip and in what a screen reader
    /// says of it (D46).
    #[test]
    fn a_tile_tells_what_the_photos_on_disk_know_also_to_a_screen_reader() {
        let home = glib::home_dir();
        let copy = |name: &str| home.join("Obrazy").join(name);
        let file = |name: &str, kind, on_disk| MediaFile {
            path: PathBuf::from(format!("/card/{name}")),
            name: name.to_owned(),
            kind,
            size: 1,
            mtime_ns: 0,
            taken: None,
            camera: None,
            duration: None,
            key: None,
            on_disk,
        };
        let files = [
            file("P1.JPG", Kind::Photo, OnDisk::There(copy("a.JPG"))),
            file("P1.RW2", Kind::Raw, OnDisk::There(copy("a.RW2"))),
            file("P2.JPG", Kind::Photo, OnDisk::There(copy("b.JPG"))),
            file("P2.RW2", Kind::Raw, OnDisk::New),
            file("P3.MP4", Kind::Video, OnDisk::Gone(copy("c.MP4"))),
            file("P4.JPG", Kind::Photo, OnDisk::New),
        ];
        let shown: Vec<(Option<String>, bool, bool)> = shots::shots(&files, true)
            .iter()
            .enumerate()
            .map(|(i, shot)| {
                let content = tile_content(i, shot);
                let hint = content.marked.then(|| {
                    let line = content
                        .tooltip
                        .lines()
                        .last()
                        .unwrap_or_default()
                        .to_owned();
                    assert!(
                        content.accessible.ends_with(&format!(", {line}")),
                        "{}",
                        content.accessible
                    );
                    line
                });
                (hint, content.marked, content.imported)
            })
            .collect();
        assert_eq!(
            shown,
            [
                (
                    Some("Imported already: ~/Obrazy/a.JPG".to_owned()),
                    true,
                    true
                ),
                (
                    Some("RAW missing, only ~/Obrazy/b.JPG is on disk".to_owned()),
                    true,
                    false
                ),
                (
                    Some("Imported before, but the copy ~/Obrazy/c.MP4 is gone".to_owned()),
                    true,
                    false
                ),
                (None, false, false),
            ]
        );
        let new = tile_content(3, &shots::shots(&files, true)[3]);
        assert_eq!(new.accessible, "P4.JPG, photo");
    }

    #[test]
    fn durations_read_like_a_clock() {
        assert_eq!(duration_text(1.92), "0:02");
        assert_eq!(duration_text(42.0), "0:42");
        assert_eq!(duration_text(725.4), "12:05");
        assert_eq!(duration_text(3723.0), "1:02:03");
    }

    /// The large preview tells when a photo was taken as the table of
    /// renaming does (D68), with its size.
    #[test]
    fn the_large_preview_tells_the_day_as_the_table_of_renaming() {
        let photo = |source| MediaFile {
            path: PathBuf::from("/card/DCIM/P1.JPG"),
            name: "P1.JPG".to_owned(),
            kind: Kind::Photo,
            size: 8_400_000,
            mtime_ns: 0,
            taken: Some(scan::Taken::new(
                crate::dates::LocalTime::from_exif("2026:06:15 12:37:42", None).unwrap(),
                source,
            )),
            camera: None,
            duration: None,
            key: None,
            on_disk: OnDisk::New,
        };
        let detail = |source| {
            let shots = shots::shots(&[photo(source)], true);
            large_content(0, &shots[0]).detail
        };
        assert_eq!(
            detail(DateSource::Exif),
            "Jun 15, 2026, 12:37:42 · 8.4\u{a0}MB"
        );
        assert_eq!(
            detail(DateSource::Modified),
            "Modified Jun 15, 2026, 12:37:42 · 8.4\u{a0}MB"
        );
    }

    /// A Live Photo is one tile marked LIVE, with the names of both files,
    /// and one of its files on disk is told apart from a RAW+JPG pair (D97).
    #[test]
    fn a_live_photo_is_one_tile_marked_live() {
        let home = glib::home_dir();
        let file = |name: &str, kind, on_disk| MediaFile {
            path: PathBuf::from(format!("/card/{name}")),
            name: name.to_owned(),
            kind,
            size: 1,
            mtime_ns: 0,
            taken: None,
            camera: None,
            duration: Some(2.9),
            key: None,
            on_disk,
        };
        let files = [
            file("IMG_1.HEIC", Kind::Photo, OnDisk::New),
            file("IMG_1.MOV", Kind::Video, OnDisk::New),
            file(
                "IMG_2.HEIC",
                Kind::Photo,
                OnDisk::There(home.join("Obrazy/b.HEIC")),
            ),
            file("IMG_2.MOV", Kind::Video, OnDisk::New),
        ];
        let shots = shots::shots(&files, true);
        assert_eq!(shots.len(), 2);
        let first = tile_content(0, &shots[0]);
        assert_eq!(first.badge.as_deref(), Some("LIVE"));
        assert!(!first.video);
        assert!(
            first.tooltip.starts_with("IMG_1.HEIC\nIMG_1.MOV\n"),
            "{}",
            first.tooltip
        );
        assert_eq!(first.accessible, "IMG_1.HEIC, photo LIVE");
        let second = tile_content(1, &shots[1]);
        assert!(
            second
                .tooltip
                .ends_with("Video missing, only ~/Obrazy/b.HEIC is on disk"),
            "{}",
            second.tooltip
        );
    }

    #[test]
    fn the_badge_of_a_video_is_how_long_it_is() {
        let video = |duration| MediaFile {
            path: PathBuf::from("/card/DCIM/P1.MP4"),
            name: "P1.MP4".to_owned(),
            kind: Kind::Video,
            size: 1,
            mtime_ns: 0,
            taken: None,
            camera: None,
            duration,
            key: None,
            on_disk: OnDisk::New,
        };
        assert_eq!(video_badge(&video(Some(42.4))), "\u{25B6} 0:42");
        assert_eq!(video_badge(&video(Some(3723.0))), "\u{25B6} 1:02:03");
        assert_eq!(video_badge(&video(None)), "MP4");
    }
}
