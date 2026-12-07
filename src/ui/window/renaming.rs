// SPDX-License-Identifier: GPL-3.0-or-later

//! What the window does for the Rename view (PLAN.md 4.11, D62): the toast
//! after a rename with “Undo”, “Undo Last Rename” in the header bar and
//! Ctrl+Z, undoing on a thread, a rename that was broken off taken back at
//! the start, and no rename while an import goes into the same folders.

use std::path::{Path, PathBuf};

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::{gettext, ngettext};
use gtk::{gio, glib};

use super::HarvestWindow;
use crate::copy::RealFs;
use crate::db::{self, Database, RenameListing, RenameState};
use crate::import::unix_now;
use crate::rename::run::{self, CannotUndo, Recovered, TakenBack};

impl HarvestWindow {
    pub(super) fn setup_renaming(&self) {
        let imp = self.imp();
        imp.rename_page.connect_closure(
            "renamed",
            false,
            glib::closure_local!(
                #[weak(rename_to = window)]
                self,
                move |_: glib::Object, id: i64, files: u32| window.renamed(id, files)
            ),
        );
        imp.rename_page.connect_closure(
            "told",
            false,
            glib::closure_local!(
                #[weak(rename_to = window)]
                self,
                move |_: glib::Object, text: String| window.toast(&text)
            ),
        );
        imp.rename_page.connect_closure(
            "running",
            false,
            glib::closure_local!(
                #[weak(rename_to = window)]
                self,
                move |_: glib::Object, running: bool| {
                    window.pause_browsing_for_rename(running);
                    window.update_undo_rename();
                }
            ),
        );
        imp.rename_page.connect_closure(
            "opened",
            false,
            glib::closure_local!(
                #[weak(rename_to = window)]
                self,
                move |_: glib::Object| {
                    window.update_content();
                    window.update_rename_lock();
                }
            ),
        );
        imp.view_stack
            .connect_visible_child_name_notify(glib::clone!(
                #[weak(rename_to = window)]
                self,
                move |_| window.update_undo_rename()
            ));
        self.update_undo_rename();
        self.recover_renames();
    }

    fn renamed(&self, id: i64, files: u32) {
        // Translators: a toast after renaming files.
        let title = ngettext("Renamed {n} file", "Renamed {n} files", files)
            .replace("{n}", &files.to_string());
        let toast = adw::Toast::new(&title);
        toast.set_button_label(Some(&gettext("_Undo")));
        toast.set_action_name(Some("win.undo-rename-id"));
        toast.set_action_target_value(Some(&id.to_variant()));
        self.imp().toast_overlay.add_toast(toast);
        self.update_undo_rename();
        self.show_journal();
    }

    /// The rename that “Undo Last Rename” undoes.
    fn last_rename(&self) -> Option<i64> {
        self.read_database("the last rename", |database| database.last_rename())
            .flatten()
    }

    /// “Undo Last Rename” is in the header bar of the Rename view while
    /// there is one.
    pub(super) fn update_undo_rename(&self) {
        let imp = self.imp();
        let last = self.last_rename();
        let renaming = imp.view_stack.visible_child_name().as_deref() == Some("rename");
        let running = imp.rename_page.is_renaming();
        imp.undo_rename_button
            .set_visible(renaming && last.is_some());
        self.action_set_enabled("win.undo-rename", renaming && last.is_some() && !running);
    }

    /// Undoes the last rename.
    pub(super) fn undo_last_rename(&self) {
        if let Some(id) = self.last_rename() {
            self.undo_rename(id);
        }
    }

    /// Undoes rename `id` on a thread.
    pub(super) fn undo_rename(&self, id: i64) {
        if self.imp().rename_page.is_renaming() {
            return;
        }
        self.action_set_enabled("win.undo-rename", false);
        self.action_set_enabled("win.undo-rename-id", false);
        self.pause_browsing_for_rename(true);
        let undone = gio::spawn_blocking(move || {
            let mut database = Database::open(&db::default_path()).map_err(|e| e.to_string())?;
            run::undo(&mut database, &RealFs, id, unix_now()).map_err(|e| undo_error(&e))
        });
        glib::spawn_future_local(glib::clone!(
            #[weak(rename_to = window)]
            self,
            async move {
                let undone = undone.await.unwrap_or_else(|_| Err(String::new()));
                window.pause_browsing_for_rename(false);
                window.action_set_enabled("win.undo-rename-id", true);
                match undone {
                    Ok(taken) => window.toast(&undone_text(&taken)),
                    Err(e) => window.toast(&not_undone_text(&e)),
                }
                window.update_undo_rename();
                window.imp().rename_page.look_again();
                window.show_journal();
                window.refresh_rename_details();
            }
        ));
    }

    /// At the start: renames that were broken off are taken back (D62).
    pub(super) fn recover_renames(&self) {
        let recovered = gio::spawn_blocking(|| {
            let mut database = Database::open(&db::default_path())?;
            run::recover(&mut database, &RealFs, unix_now())
        });
        glib::spawn_future_local(glib::clone!(
            #[weak(rename_to = window)]
            self,
            async move {
                let recovered = match recovered.await {
                    Ok(Ok(recovered)) => recovered,
                    Ok(Err(e)) => {
                        glib::g_warning!("harvest", "cannot take back broken off renames: {e}");
                        Vec::new()
                    }
                    Err(_) => Vec::new(),
                };
                for one in &recovered {
                    window.toast(&recovered_text(one));
                }
                if !recovered.is_empty() {
                    window.update_undo_rename();
                    window.show_journal();
                }
            }
        ));
    }

    /// No rename while an import goes into the same folders.
    pub(super) fn update_rename_lock(&self) {
        let destination = self
            .import_is_running()
            .then(|| self.import_destination())
            .flatten();
        self.imp().rename_page.set_importing(destination);
    }

    /// Shows `root` on the Rename view, with only `only` of its files when
    /// some were opened or dropped (the tour and `HARVEST_DEBUG_RENAME`).
    #[cfg(debug_assertions)]
    pub fn open_for_renaming(
        &self,
        root: PathBuf,
        only: Option<std::collections::HashSet<PathBuf>>,
    ) {
        let imp = self.imp();
        imp.view_stack.set_visible_child_name("rename");
        imp.rename_page.open(root, only);
        self.update_rename_lock();
    }

    /// The widget of the Rename view (debug builds act on it).
    #[cfg(debug_assertions)]
    pub fn rename_page(&self) -> gtk::Widget {
        self.imp().rename_page.clone().upcast()
    }

    /// Shows the details of `rename` in the Log.
    pub(super) fn open_rename(&self, rename: RenameListing) {
        let imp = self.imp();
        self.show_rename_details(rename);
        if imp.journal_view.visible_page_tag().as_deref() != Some("rename") {
            imp.journal_view.push_by_tag("rename");
        }
        self.update_content();
    }

    /// The details of a rename: what it did, the files with their new names
    /// over the old ones, and “Undo Rename” while it is done.
    fn show_rename_details(&self, rename: RenameListing) {
        let imp = self.imp();
        let files = self
            .read_database("the files of the rename", |database| {
                database.files_of_rename(rename.id)
            })
            .unwrap_or_default();
        imp.renamed_title.set_label(&renamed_title(&rename));
        let folder = crate::sources::display_path(Path::new(&rename.root), &glib::home_dir());
        imp.renamed_subtitle.set_label(&format!(
            "{folder} · {}",
            super::day_and_time(rename.started_at)
        ));
        while let Some(row) = imp.renamed_list.row_at_index(0) {
            imp.renamed_list.remove(&row);
        }
        let name = |path: &str| {
            Path::new(path)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default()
        };
        for file in files.iter().take(SHOWN_FILES) {
            let row = adw::ActionRow::builder()
                .title(glib::markup_escape_text(&name(&file.new_path)))
                .subtitle(glib::markup_escape_text(&name(&file.old_path)))
                .build();
            imp.renamed_list.append(&row);
        }
        let more = files.len().saturating_sub(SHOWN_FILES);
        imp.renamed_more.set_label(&more_files_text(more));
        imp.renamed_more.set_visible(more > 0);
        imp.renamed_list.set_visible(!files.is_empty());
        let done = rename.state == RenameState::Done;
        imp.renamed_undo.set_visible(done);
        imp.renamed_undo
            .set_action_target_value(Some(&rename.id.to_variant()));
        if let Some(page) = imp.journal_view.find_page("rename") {
            page.set_title(&super::journal::rename_title(&rename));
        }
        imp.journal_rename.replace(Some(rename));
    }

    /// Reads the rename shown in the Log again, after an undo.
    fn refresh_rename_details(&self) {
        let shown = self.imp().journal_rename.borrow().as_ref().map(|r| r.id);
        let Some(shown) = shown else {
            return;
        };
        let renames = self.read_database("the renames", |database| database.renames());
        if let Some(rename) =
            renames.and_then(|renames| renames.into_iter().find(|r| r.id == shown))
        {
            self.show_rename_details(rename);
        }
    }

    /// “Open in Files” on the details of a rename: the folder it was in.
    pub(super) fn open_renamed(&self) {
        let root = self
            .imp()
            .journal_rename
            .borrow()
            .as_ref()
            .map(|r| PathBuf::from(&r.root));
        if let Some(folder) = root {
            self.open_folder(&folder);
        }
    }

    /// What the app was opened with: a folder under the destination of the
    /// imports, or a file, is renamed; any other folder, a card or not, is
    /// imported from (D63).
    pub fn open_paths(&self, paths: &[PathBuf]) {
        let destination = self.destination();
        let (rest, imported): (Vec<PathBuf>, Vec<PathBuf>) = paths
            .iter()
            .cloned()
            .partition(|path| is_renamed_when_opened(path, &destination, crate::portal::host_path));
        for folder in &imported {
            self.open_card(folder);
        }
        if !rest.is_empty() {
            self.imp().view_stack.set_visible_child_name("rename");
            self.imp().rename_page.open_paths(&rest);
            self.update_rename_lock();
        }
    }

    /// The Rename view is shown.
    pub(super) fn shows_renaming(&self) -> bool {
        self.imp().view_stack.visible_child_name().as_deref() == Some("rename")
    }
}

/// How many files the details of a rename list.
const SHOWN_FILES: usize = 200;

/// “Renamed 312 files”, or what was undone of it.
fn renamed_title(rename: &RenameListing) -> String {
    let n = u32::try_from(rename.files).unwrap_or(u32::MAX);
    match rename.state {
        RenameState::Undone if rename.back < rename.files => {
            // Translators: the title of the details of a rename that was
            // undone but for some files.
            ngettext("Undid {done} of {n} file", "Undid {done} of {n} files", n)
                .replace("{done}", &rename.back.to_string())
                .replace("{n}", &rename.files.to_string())
        }
        RenameState::Undone => ngettext(
            "Undid the rename of {n} file",
            "Undid the rename of {n} files",
            n,
        )
        .replace("{n}", &rename.files.to_string()),
        _ => ngettext("Renamed {n} file", "Renamed {n} files", n)
            .replace("{n}", &rename.files.to_string()),
    }
}

/// “and 112 more”, under the files listed.
fn more_files_text(more: usize) -> String {
    let n = u32::try_from(more).unwrap_or(u32::MAX);
    // Translators: under the files listed in the details of a rename.
    ngettext("and {n} more file", "and {n} more files", n).replace("{n}", &more.to_string())
}

/// Opened from Files, `path` is renamed: a file, or a folder in
/// `destination`, where the imports put their copies. A folder the document
/// portal gives to a sandbox is where `host` says it is on the computer;
/// there the sandbox may not see it.
fn is_renamed_when_opened(
    path: &Path,
    destination: &Path,
    host: impl Fn(&Path) -> PathBuf,
) -> bool {
    if !path.is_dir() {
        return true;
    }
    let real = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_owned());
    let place = |path: &Path| real(&host(&real(path)));
    place(path).starts_with(place(destination))
}

fn undo_error(e: &CannotUndo) -> String {
    match e {
        CannotUndo::NotDone => gettext("it is not done"),
        CannotUndo::Newer => gettext("a later rename has moved some of its files: undo that first"),
        CannotUndo::Busy => gettext("another rename is going on there"),
        CannotUndo::Open(crate::rename::CannotOpen::Card) => {
            gettext("the folder is on the card of a camera")
        }
        CannotUndo::Open(crate::rename::CannotOpen::Io(e)) => e.to_string(),
        CannotUndo::Database(e) => e.to_string(),
    }
}

fn not_undone_text(reason: &str) -> String {
    // Translators: {reason} says why a rename cannot be undone.
    gettext("The rename cannot be undone: {reason}").replace("{reason}", reason)
}

fn undone_text(taken: &TakenBack) -> String {
    let of = u32::try_from(taken.of).unwrap_or(u32::MAX);
    if taken.back == taken.of {
        // Translators: a toast after a rename was undone.
        ngettext(
            "Undid the rename of {n} file",
            "Undid the rename of {n} files",
            of,
        )
        .replace("{n}", &taken.of.to_string())
    } else {
        // Translators: a toast after a rename was undone in part: the
        // others were changed or moved since.
        ngettext("Undid {done} of {n} file", "Undid {done} of {n} files", of)
            .replace("{done}", &taken.back.to_string())
            .replace("{n}", &taken.of.to_string())
    }
}

fn recovered_text(recovered: &Recovered) -> String {
    let folder = folder_name(&recovered.root);
    match &recovered.taken {
        Some(taken) if !taken.again => {
            // Translators: a toast at the start: {folder} is a folder.
            gettext("A rename in {folder} that was broken off was undone")
                .replace("{folder}", &folder)
        }
        // Translators: a toast at the start: {folder} is a folder that is
        // not there, or cannot be written now.
        _ => gettext("A rename in {folder} that was broken off is undone at the next start")
            .replace("{folder}", &folder),
    }
}

fn folder_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TestDir;

    #[test]
    fn a_folder_opened_from_files_is_renamed_only_in_the_destination() {
        let dir = TestDir::new();
        dir.write("Pictures/2024/P1.JPG", b"photo");
        dir.write("card/DCIM/100/P1.JPG", b"photo");
        dir.write("elsewhere/P1.JPG", b"photo");
        let destination = dir.path().join("Pictures");
        let renamed = |path: &str| {
            is_renamed_when_opened(&dir.path().join(path), &destination, Path::to_owned)
        };
        assert!(renamed("Pictures") && renamed("Pictures/2024"));
        assert!(!renamed("card") && !renamed("elsewhere") && !renamed(""));
        // A file is renamed wherever it is; a link goes by where it leads.
        assert!(renamed("elsewhere/P1.JPG"));
        std::os::unix::fs::symlink(
            dir.path().join("elsewhere"),
            dir.path().join("Pictures/link"),
        )
        .unwrap();
        assert!(!renamed("Pictures/link"));
    }

    /// A folder of the portal is seen by the sandbox where the portal has
    /// it, and is in the destination by the path it has on the computer.
    #[test]
    fn a_folder_of_the_portal_goes_by_its_place_on_the_computer() {
        let dir = TestDir::new();
        dir.write("doc/ab12/sesja/P1.JPG", b"photo");
        dir.write("doc/cd34/karta/P1.JPG", b"photo");
        let on_computer = |path: &Path| {
            let inside = path
                .strip_prefix(dir.path().join("doc"))
                .map(Path::to_owned);
            match inside
                .ok()
                .and_then(|p| p.iter().next().map(ToOwned::to_owned))
            {
                Some(id) if id == "ab12" => PathBuf::from("/home/ala/Obrazy/sesja"),
                Some(id) if id == "cd34" => PathBuf::from("/home/ala/Pobrane/karta"),
                _ => path.to_owned(),
            }
        };
        let renamed = |path: &str| {
            let path = dir.path().join(path);
            is_renamed_when_opened(&path, Path::new("/home/ala/Obrazy"), on_computer)
        };
        assert!(renamed("doc/ab12/sesja"));
        assert!(!renamed("doc/cd34/karta"));
    }
}
