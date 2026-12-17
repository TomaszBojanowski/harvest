// SPDX-License-Identifier: GPL-3.0-or-later

//! The bar at the bottom of the window (PLAN.md 5; docs/makiety/README.md,
//! 01): how many files are selected, their size and the free space on the
//! disk of the destination folder, with a button whose menu has “Select
//! All”, “Select Only New” and “Select None” (D30, D48, D82) and “Hide
//! Already Imported” (D85). It counts
//! files, not shots (D29): a RAW+JPG pair is two. It shows on the Import
//! view while the shots of a source are shown, and follows the selection as
//! it changes.
//!
//! The free space is read when the destination changes and when the
//! window comes to the front: something else may have filled the disk.

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::{gettext, ngettext};
use gtk::glib;

use super::HarvestWindow;
use crate::scan::MediaFile;
use crate::selection::Selection;
use crate::shots::Shot;
use crate::ui::count;

impl HarvestWindow {
    pub(super) fn setup_bar(&self) {
        self.connect_is_active_notify(|window| {
            if window.is_active() {
                window.read_destination_space();
            }
        });
        // A narrow window has no room for the number on the button.
        self.imp().switcher_bar.connect_reveal_notify(glib::clone!(
            #[weak(rename_to = window)]
            self,
            move |_| window.update_bar()
        ));
        self.action_set_enabled("win.import", false);
    }

    /// Shows the bar while the shots of a source are shown, with what is
    /// selected now.
    pub(super) fn update_bar(&self) {
        let imp = self.imp();
        let on_files = self.shows_view("import")
            && imp.source_stack.visible_child_name().as_deref() == Some("files");
        let list = self.shown_list().filter(|_| on_files);
        // At once, not slid in: the list under it is laid out once.
        imp.selection_bar.set_visible(list.is_some());
        let Some(list) = list else {
            self.action_set_enabled("win.import", false);
            return;
        };
        let (files, size) = selected_files(list.shots(), &list.selection());
        let narrow = self.is_narrow();
        let free = imp.destination_free.get();
        imp.selection_label.set_label(&if narrow {
            narrow_bar_text(files, size)
        } else {
            bar_text(files, size, free)
        });
        imp.import_button.set_label(&import_text(files, narrow));
        self.action_set_enabled("win.import", files > 0 && self.imp().job.borrow().is_none());
        if self.import_is_open() {
            self.update_import();
        }
    }

    /// The window is up to 600 sp wide, the views at its bottom
    /// (window.ui).
    pub(super) fn is_narrow(&self) -> bool {
        self.imp().switcher_bar.reveals()
    }

    /// The text of the bar now (debug builds, for the tour).
    #[cfg(debug_assertions)]
    pub(super) fn bar_label(&self) -> String {
        self.imp().selection_label.label().to_string()
    }

    /// The text the bar has for the selection of the source shown (debug
    /// builds, for the tour).
    #[cfg(debug_assertions)]
    pub(super) fn expected_bar_label(&self) -> Option<String> {
        let list = self.shown_list()?;
        let (files, size) = selected_files(list.shots(), &list.selection());
        Some(if self.is_narrow() {
            narrow_bar_text(files, size)
        } else {
            bar_text(files, size, self.imp().destination_free.get())
        })
    }
}

/// The files of the selected shots.
pub(super) fn files_of_selected<'a>(
    shots: &'a [Shot],
    selection: &'a Selection,
) -> impl Iterator<Item = &'a MediaFile> + 'a {
    (shots.iter().enumerate())
        .filter(|(i, _)| selection.is_selected(*i))
        .flat_map(|(_, shot)| shot.files())
}

/// The files imported of the selected shots, and their size.
pub(super) fn selected_files(shots: &[Shot], selection: &Selection) -> (usize, u64) {
    files_of_selected(shots, selection)
        .fold((0, 0), |(files, size), file| (files + 1, size + file.size))
}

/// “Import 141 Files”, or only “Import…” in a narrow window.
fn import_text(files: usize, narrow: bool) -> String {
    if narrow {
        // Translators: the button that opens the import panel, in a narrow
        // window.
        return gettext("Import…");
    }
    let count = count(files);
    // Translators: the button that opens the import panel.
    ngettext("Import {n} File", "Import {n} Files", count).replace("{n}", &files.to_string())
}

/// “141 files · 16.1 GB”, on one line of a narrow window.
fn narrow_bar_text(files: usize, size: u64) -> String {
    let count = count(files);
    let files = ngettext("{n} file", "{n} files", count).replace("{n}", &files.to_string());
    format!("{files} · {}", glib::format_size(size))
}

/// “141 files selected · 16.1 GB · 718 GB free on disk”.
fn bar_text(files: usize, size: u64, free: Option<u64>) -> String {
    let count = count(files);
    let mut parts = vec![
        ngettext("{n} file selected", "{n} files selected", count)
            .replace("{n}", &files.to_string()),
        glib::format_size(size).to_string(),
    ];
    if let Some(free) = free {
        // Translators: the free space on the disk of the destination
        // folder, in the bar under the photos.
        parts.push(gettext("{free} free on disk").replace("{free}", &glib::format_size(free)));
    }
    parts.join(" · ")
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::on_disk::OnDisk;
    use crate::scan::{Kind, MediaFile};
    use crate::shots;

    fn file(name: &str, kind: Kind, size: u64) -> MediaFile {
        MediaFile {
            path: PathBuf::from(format!("/card/{name}")),
            name: name.to_owned(),
            kind,
            size,
            mtime_ns: 0,
            taken: None,
            camera: None,
            duration: None,
            key: None,
            on_disk: OnDisk::New,
        }
    }

    #[test]
    fn the_bar_counts_the_files_of_the_selected_shots() {
        let files = [
            file("P1.JPG", Kind::Photo, 1_000_000),
            file("P1.RW2", Kind::Raw, 2_000_000),
            file("P2.MP4", Kind::Video, 30_000_000),
            file("P3.JPG", Kind::Photo, 500_000),
        ];
        let shots = shots::shots(&files, true);
        let mut selection = Selection::all(shots.len());
        assert_eq!(selected_files(&shots, &selection), (4, 33_500_000));
        // The pair is two files; the video is cleared.
        selection.toggle(1);
        assert_eq!(selected_files(&shots, &selection), (3, 3_500_000));
        // Without its RAW file it is one (D65).
        let shots = shots::shots(&files, false);
        assert_eq!(selected_files(&shots, &selection), (2, 1_500_000));
        assert_eq!(
            bar_text(3, 3_500_000, Some(718_000_000_000)),
            "3 files selected · 3.5\u{a0}MB · 718.0\u{a0}GB free on disk"
        );
        assert_eq!(bar_text(1, 0, None), "1 file selected · 0 bytes");
        assert_eq!(narrow_bar_text(5, 17_800), "5 files · 17.8\u{a0}kB");
        assert_eq!(narrow_bar_text(1, 0), "1 file · 0 bytes");
        assert_eq!(import_text(3, false), "Import 3 Files");
        assert_eq!(import_text(1, false), "Import 1 File");
        assert_eq!(import_text(3, true), "Import…");
    }
}
