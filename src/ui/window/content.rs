// SPDX-License-Identifier: GPL-3.0-or-later

//! The content of the Import view: the files of the source shown, as a
//! scan reads them (PLAN.md 4.2), or the empty state.
//!
//! A source is scanned the first time it is shown, on a thread of its own;
//! what it found stays until the source goes away, or a folder is
//! refreshed. The shots are a grid of thumbnails (PLAN.md 5.1): a tile a
//! shot, a JPEG and its RAW file together (D14).

use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::{gettext, ngettext};
use gtk::{gio, glib};

use super::HarvestWindow;
use super::sidebar::icon_name;
use crate::config;
use crate::scan::{self, Contents, DateSource, Event, Kind, MediaFile};
use crate::shots::{self, Shot};
use crate::sources::Source;
use crate::thumbs::ThumbKey;
use crate::ui::thumbnails::ThumbnailLoader;
use crate::ui::tile::{Tile, TileContent};

/// What is known of the files of a source.
pub enum Scan {
    Running {
        id: u64,
        _stop: Stop,
        done: usize,
        /// Known once the folders have been listed.
        total: Option<usize>,
    },
    Done {
        contents: Contents,
        /// The shots, as `glib::BoxedAnyObject`s holding a `Shot`.
        model: gio::ListStore,
    },
    Failed(io::Error),
}

/// Stops its scan when dropped: when the source goes away, or once the
/// scan is done.
pub struct Stop(Arc<AtomicBool>);

impl Drop for Stop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

impl HarvestWindow {
    pub(super) fn setup_content(&self) {
        let imp = self.imp();
        let cache = glib::user_cache_dir()
            .join(config::APP_ID)
            .join("thumbnails");
        let loader = ThumbnailLoader::new(&cache);
        loader.set_viewport(&imp.grid_scroll);
        imp.file_grid.set_factory(Some(&tile_factory(&loader)));
        let _ = imp.thumbnails.set(loader);
    }

    /// Reads the folder shown again (`win.refresh`): its files may have
    /// changed. A card does not change while it is in the reader.
    pub(super) fn refresh(&self) {
        let imp = self.imp();
        let current = imp.current.borrow().clone();
        let mut list = imp.sources.borrow_mut();
        let Some(entry) = list
            .iter_mut()
            .find(|e| Some(&e.item) == current.as_ref() && !e.source.is_card())
        else {
            return;
        };
        // Dropping the scan stops it if it still runs.
        entry.scan = None;
        drop(list);
        if let Some(loader) = imp.thumbnails.get() {
            loader.clear_failures();
        }
        self.update_content();
    }

    /// Shows the files of the source of the selected item, scanning it
    /// first, or the empty state. The window is named after the source on
    /// the Import view only.
    pub(super) fn update_content(&self) {
        let imp = self.imp();
        self.action_set_enabled("win.refresh", self.shows_folder());
        if imp.view_stack.visible_child_name().as_deref() != Some("import") {
            imp.window_title.set_title("Harvest");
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
        let Some(index) = index else {
            imp.source_stack.set_visible_child_name("empty");
            imp.window_title.set_title("Harvest");
            imp.window_title.set_subtitle("");
            return;
        };
        if imp.sources.borrow()[index].scan.is_none() {
            self.start_scan(index);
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
            Scan::Done { contents, model } => {
                self.show_files(model);
                let note = note_text(contents);
                imp.scan_note.set_label(&note);
                imp.scan_note.set_visible(!note.is_empty());
                imp.scan_note.set_tooltip_text(
                    (!note.is_empty())
                        .then(|| note_details(contents))
                        .as_deref(),
                );
                subtitle = summary_text(contents);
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

    fn start_scan(&self, index: usize) {
        let imp = self.imp();
        let id = imp.next_scan.get();
        imp.next_scan.set(id + 1);
        let stop = Arc::new(AtomicBool::new(false));
        let root = imp.sources.borrow()[index].source.scan_root();
        let events = scan::start(root, stop.clone());
        imp.sources.borrow_mut()[index].scan = Some(Scan::Running {
            id,
            _stop: Stop(stop),
            done: 0,
            total: None,
        });
        // Weak, so that a scan does not keep the window.
        let window = self.downgrade();
        glib::spawn_future_local(async move {
            while let Ok(event) = events.recv().await {
                let Some(window) = window.upgrade() else {
                    break;
                };
                window.scan_event(id, event);
            }
        });
    }

    /// An event of scan `id`; the scan may be gone with its source.
    fn scan_event(&self, id: u64, event: Event) {
        let imp = self.imp();
        let shown = {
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
                Event::Finished(Ok(contents)) => {
                    let model = gio::ListStore::new::<glib::BoxedAnyObject>();
                    let items: Vec<_> = shots::shots(&contents.files)
                        .into_iter()
                        .map(glib::BoxedAnyObject::new)
                        .collect();
                    model.extend_from_slice(&items);
                    entry.scan = Some(Scan::Done { contents, model });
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
            imp.current.borrow().as_ref() == Some(&entry.item)
        };
        if shown {
            self.update_content();
        }
    }

    /// Scrolls the grid to `fraction` of its height (debug builds).
    #[cfg(debug_assertions)]
    pub fn scroll_files(&self, fraction: f64) {
        let adjustment = self.imp().grid_scroll.vadjustment();
        let range = adjustment.upper() - adjustment.page_size();
        adjustment.set_value(adjustment.lower() + range * fraction.clamp(0.0, 1.0));
    }

    /// The Import view shows a folder chosen by the user.
    fn shows_folder(&self) -> bool {
        let imp = self.imp();
        let on_import = imp.view_stack.visible_child_name().as_deref() == Some("import");
        let current = imp.current.borrow();
        on_import
            && imp
                .sources
                .borrow()
                .iter()
                .any(|e| Some(&e.item) == current.as_ref() && !e.source.is_card())
    }

    /// Puts `model` into the grid, unless it is there already: setting it
    /// again would scroll back to the top. The thumbnails of the shots not
    /// on screen are made meanwhile, in their order.
    fn show_files(&self, model: &gio::ListStore) {
        let imp = self.imp();
        let grid = &imp.file_grid;
        let shown = grid
            .model()
            .and_downcast::<gtk::NoSelection>()
            .and_then(|s| s.model());
        if shown.as_ref() == Some(model.upcast_ref()) {
            return;
        }
        grid.set_model(Some(&gtk::NoSelection::new(Some(model.clone()))));
        if let Some(loader) = imp.thumbnails.get() {
            let keys = model
                .iter::<glib::BoxedAnyObject>()
                .flatten()
                .map(|shot| key_of(&shot.borrow::<Shot>().main))
                .collect();
            loader.prefetch(keys);
        }
    }
}

/// A tile a shot; it asks `loader` for its thumbnail while bound.
fn tile_factory(loader: &ThumbnailLoader) -> gtk::SignalListItemFactory {
    let factory = gtk::SignalListItemFactory::new();
    let setup_loader = loader.clone();
    factory.connect_setup(move |_, item| {
        let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        let tile = Tile::default();
        let loader = setup_loader.clone();
        tile.connect_bounds_changed(move |tile| loader.refresh(tile));
        item.set_child(Some(&tile));
    });
    let bind_loader = loader.clone();
    factory.connect_bind(move |_, item| {
        let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        let (Some(shot), Some(tile)) = (
            item.item().and_downcast::<glib::BoxedAnyObject>(),
            item.child().and_downcast::<Tile>(),
        ) else {
            return;
        };
        let content = tile_content(&shot.borrow::<Shot>());
        let key = content.key.clone();
        tile.set_content(content);
        bind_loader.request(&key, &tile);
    });
    let unbind_loader = loader.clone();
    factory.connect_unbind(move |_, item| {
        let Some(tile) = item
            .downcast_ref::<gtk::ListItem>()
            .and_then(|i| i.child())
            .and_downcast::<Tile>()
        else {
            return;
        };
        unbind_loader.release(&tile);
        tile.clear();
    });
    factory
}

fn tile_content(shot: &Shot) -> TileContent {
    let main = &shot.main;
    let taken = main.taken.as_ref();
    let badge = match (main.kind, &shot.raw) {
        (Kind::Video, _) => Some(video_badge(main)),
        (_, Some(_)) => Some("RAW+JPG".to_owned()),
        (Kind::Raw, None) => Some("RAW".to_owned()),
        _ => None,
    };
    let mut tooltip = main.name.clone();
    if let Some(raw) = &shot.raw {
        tooltip.push('\n');
        tooltip.push_str(&raw.name);
    }
    tooltip.push('\n');
    tooltip.push_str(&detail_text(main));
    TileContent {
        key: key_of(main),
        video: main.kind == Kind::Video,
        time: taken.map(|t| format!("{:02}:{:02}", t.time.hour, t.time.minute)),
        modified: taken.is_some_and(|t| t.source == DateSource::Modified),
        badge,
        tooltip,
    }
}

fn key_of(file: &MediaFile) -> ThumbKey {
    ThumbKey {
        path: file.path.clone(),
        size: file.size,
        mtime_ns: file.mtime_ns,
    }
}

/// “MP4 · 0:42”: the kind of file and how long it is.
fn video_badge(file: &MediaFile) -> String {
    let ext = file
        .path
        .extension()
        .map(|e| e.to_string_lossy().to_uppercase())
        .unwrap_or_default();
    match file.duration {
        Some(seconds) => format!("{ext} · {}", duration_text(seconds)),
        None => ext,
    }
}

/// `0:42`, `12:05`, `1:02:03`.
fn duration_text(seconds: f64) -> String {
    let total = seconds.round() as u64;
    let (h, m, s) = (total / 3600, total / 60 % 60, total % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

fn reading_title(source: &Source) -> String {
    if source.is_card() {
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
        total as u32,
    )
    .replace("{done}", &done.to_string())
    .replace("{total}", &total.to_string())
}

/// “2026-10-07 20:03:04.832 · 8.4 MB”, with the time marked when it is
/// only the time the file was modified (PLAN.md 4.4).
fn detail_text(file: &MediaFile) -> String {
    let time = match &file.taken {
        Some(taken) if taken.source == DateSource::Modified => {
            // Translators: the file has no time it was taken, only the
            // time it was modified.
            gettext("Modified {time}").replace("{time}", &taken.time.iso())
        }
        Some(taken) => taken.time.iso(),
        None => gettext("No date"),
    };
    format!("{time} · {}", glib::format_size(file.size))
}

/// “590 photos, 53 RAW files, 10 videos · 9.0 GB”, for the subtitle of the
/// window.
fn summary_text(contents: &Contents) -> String {
    let parts: Vec<String> = [Kind::Photo, Kind::Raw, Kind::Video]
        .into_iter()
        .filter_map(|kind| {
            let n = contents.files.iter().filter(|f| f.kind == kind).count();
            (n > 0).then(|| count_text(kind, n))
        })
        .collect();
    let size: u64 = contents.files.iter().map(|f| f.size).sum();
    format!("{} · {}", parts.join(", "), glib::format_size(size))
}

/// “590 photos”, “53 RAW files”, “10 videos”.
fn count_text(kind: Kind, n: usize) -> String {
    let text = match kind {
        Kind::Photo => ngettext("{n} photo", "{n} photos", n as u32),
        Kind::Raw => ngettext("{n} RAW file", "{n} RAW files", n as u32),
        Kind::Video => ngettext("{n} video", "{n} videos", n as u32),
    };
    text.replace("{n}", &n.to_string())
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
                others as u32,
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
                unreadable as u32,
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
        .map(|(path, why)| format!("{}: {why}", path.display()))
        .chain(contents.others.iter().map(|p| p.display().to_string()))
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
    let title = if source.is_card() {
        gettext("Cannot Read Card")
    } else {
        gettext("Cannot Read Folder")
    };
    (title, error.to_string())
}

#[cfg(test)]
mod tests {
    use super::duration_text;

    #[test]
    fn durations_read_like_a_clock() {
        assert_eq!(duration_text(1.92), "0:02");
        assert_eq!(duration_text(42.0), "0:42");
        assert_eq!(duration_text(725.4), "12:05");
        assert_eq!(duration_text(3723.0), "1:02:03");
    }
}
