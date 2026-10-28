//! The content of the Import view: the files of the source shown, as a
//! scan reads them (PLAN.md 4.2), or the empty state.
//!
//! A source is scanned the first time it is shown, on a thread of its own;
//! what it found stays until the source goes away. Until M1 step 4 the
//! files are a plain list with their time and size.

use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::{gettext, ngettext};
use gtk::{gio, glib, pango};

use super::HarvestWindow;
use super::sidebar::icon_name;
use crate::scan::{self, Contents, DateSource, Event, Kind, MediaFile};
use crate::sources::Source;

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
        /// The files, as `glib::BoxedAnyObject`s holding a `MediaFile`.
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
        self.imp().file_list.set_factory(Some(&file_factory()));
    }

    /// Shows the files of the source of the selected item, scanning it
    /// first, or the empty state. The window is named after the source on
    /// the Import view only.
    pub(super) fn update_content(&self) {
        let imp = self.imp();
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
                    let items: Vec<_> = contents
                        .files
                        .iter()
                        .cloned()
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

    /// Puts `model` into the list, unless it is there already: setting it
    /// again would scroll back to the top.
    fn show_files(&self, model: &gio::ListStore) {
        let list = &self.imp().file_list;
        let shown = list
            .model()
            .and_downcast::<gtk::NoSelection>()
            .and_then(|s| s.model());
        if shown.as_ref() != Some(model.upcast_ref()) {
            list.set_model(Some(&gtk::NoSelection::new(Some(model.clone()))));
        }
    }
}

/// Rows of an icon, the name of the file, and its time and size below.
fn file_factory() -> gtk::SignalListItemFactory {
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(|_, item| {
        let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        let name = gtk::Label::builder()
            .xalign(0.0)
            .ellipsize(pango::EllipsizeMode::Middle)
            .build();
        let detail = gtk::Label::builder()
            .xalign(0.0)
            .ellipsize(pango::EllipsizeMode::End)
            .css_classes(["caption", "dimmed"])
            .build();
        let texts = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .valign(gtk::Align::Center)
            .hexpand(true)
            .build();
        texts.append(&name);
        texts.append(&detail);
        let row = gtk::Box::builder()
            .spacing(12)
            .margin_top(6)
            .margin_bottom(6)
            .margin_start(12)
            .margin_end(12)
            .build();
        row.append(&gtk::Image::new());
        row.append(&texts);
        item.set_child(Some(&row));
    });
    factory.connect_bind(|_, item| {
        let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        let (Some(file), Some(row)) = (
            item.item().and_downcast::<glib::BoxedAnyObject>(),
            item.child(),
        ) else {
            return;
        };
        let file = file.borrow::<MediaFile>();
        let icon = row.first_child().and_downcast::<gtk::Image>();
        let texts = icon.as_ref().and_then(|i| i.next_sibling());
        let name = texts
            .and_then(|t| t.first_child())
            .and_downcast::<gtk::Label>();
        let detail = name
            .as_ref()
            .and_then(|n| n.next_sibling())
            .and_downcast::<gtk::Label>();
        let (Some(icon), Some(name), Some(detail)) = (icon, name, detail) else {
            return;
        };
        icon.set_icon_name(Some(match file.kind {
            Kind::Photo | Kind::Raw => "image-x-generic-symbolic",
            Kind::Video => "video-x-generic-symbolic",
        }));
        name.set_label(&file.name);
        detail.set_label(&detail_text(&file));
    });
    factory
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
