// SPDX-License-Identifier: GPL-3.0-or-later

//! What the window does for the Rename view (PLAN.md 4.11, D62): the toast
//! after a rename with “Undo”, the button of the last one in the header bar and
//! Ctrl+Z, undoing on a thread, a rename that was broken off taken back at
//! the start, and no rename or undo while an import goes into the same
//! folders or files are deleted from a card.

use std::path::{Path, PathBuf};

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::{gettext, ngettext};
use gtk::{gio, glib};

use super::HarvestWindow;
use crate::copy::RealFs;
use crate::db::{self, Database, FileOfRename, RenameListing, RenameState, RenamedState};
use crate::import::unix_now;
use crate::rename::plan::is_comments;
use crate::rename::run::{self, CannotUndo, Recovered, TakenBack};
use crate::ui::count;
use crate::ui::rename_page;
use crate::ui::{database_said, system_said};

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
                    window.set_renaming(running);
                    window.update_undo_rename();
                    // Stopped on closing, the files have their old names
                    // again by now.
                    if !running && window.imp().close_after_rename.take() {
                        window.close();
                    }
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

    /// Before the window closes: during a rename it asks, as during an
    /// import (D75); stopped, the rename gives the files their old names
    /// back, and the window closes then. `true` when the window is to stay
    /// for now.
    pub(super) fn asks_before_closing_rename(&self) -> bool {
        let imp = self.imp();
        if !imp.rename_page.is_renaming() {
            // An undo cannot be stopped: the window closes once it is over.
            let undoing = self.files_are_renamed();
            if undoing {
                imp.close_after_rename.set(true);
            }
            return undoing;
        }
        if !imp.close_after_rename.get() && self.visible_dialog().is_none() {
            self.ask_to_stop_and_close(
                &stop_rename_heading(),
                &gettext("The files renamed so far get their old names back."),
                &gettext("_Keep Renaming"),
                |window| {
                    window.imp().close_after_rename.set(true);
                    let _ =
                        WidgetExt::activate_action(&*window.imp().rename_page, "rename.stop", None);
                },
            );
        }
        true
    }

    fn renamed(&self, id: i64, files: u32) {
        let toast = adw::Toast::new(&renamed_text(u64::from(files)));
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
        let renaming = self.shows_view("rename");
        let running = self.files_are_renamed();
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

    /// Undoes rename `id` on a thread, but not while a rename would have to
    /// wait.
    pub(super) fn undo_rename(&self, id: i64) {
        if self.files_are_renamed() {
            return;
        }
        let waits_for = self
            .listed_rename(id)
            .and_then(|rename| self.rename_waits_for(Path::new(&rename.root)));
        if let Some(waits_for) = waits_for {
            self.toast(&waits_for);
            return;
        }
        self.action_set_enabled("win.undo-rename", false);
        self.action_set_enabled("win.undo-rename-id", false);
        self.set_renaming(true);
        #[cfg(debug_assertions)]
        let working = self.working("undoing a rename");
        let undone = gio::spawn_blocking(move || {
            let mut database =
                Database::open(&db::default_path()).map_err(|e| database_said(&e))?;
            rename_page::undo(&mut database, id).map_err(|e| undo_error(&e))
        });
        glib::spawn_future_local(glib::clone!(
            #[weak(rename_to = window)]
            self,
            async move {
                #[cfg(debug_assertions)]
                let _working = working;
                let undone = undone.await.unwrap_or_else(|_| Err(String::new()));
                window.set_renaming(false);
                if window.imp().close_after_rename.take() {
                    window.close();
                    return;
                }
                window.action_set_enabled("win.undo-rename-id", true);
                match undone {
                    Ok(taken) => window.undone(id, &taken),
                    Err(e) => window.toast(&not_undone_text(&e)),
                }
                window.update_undo_rename();
                window.imp().rename_page.look_again();
                window.show_journal();
                window.refresh_rename_details();
            }
        ));
    }

    /// Rename `id` was undone: a toast says so, with the numbers of the Log.
    /// When some files kept their new names, its button shows which (D86).
    fn undone(&self, id: i64, taken: &TakenBack) {
        // Not listed while something is still to be taken back.
        let listed = self.listed_rename(id);
        let (back, of) = listed
            .as_ref()
            .map_or((taken.back as u64, taken.of as u64), |r| (r.back, r.files));
        let toast = adw::Toast::new(&undone_text(back, of));
        if listed.is_some() && back < of {
            toast.set_button_label(Some(&gettext("_Show")));
            toast.set_action_name(Some("win.show-rename"));
            toast.set_action_target_value(Some(&id.to_variant()));
        }
        self.imp().toast_overlay.add_toast(toast);
    }

    fn listed_rename(&self, id: i64) -> Option<RenameListing> {
        let renames = self.read_database("the renames", |database| database.renames())?;
        renames.into_iter().find(|rename| rename.id == id)
    }

    /// Shows the details of rename `id` in the Log.
    pub(super) fn show_rename(&self, id: i64) {
        let Some(rename) = self.listed_rename(id) else {
            return;
        };
        self.imp().view_stack.set_visible_child_name("log");
        // “Back” from them leads to the list, whatever was shown before.
        self.imp().journal_view.pop_to_tag("imports");
        self.open_rename(rename);
    }

    /// At the start: renames that were broken off are taken back (D62).
    pub(super) fn recover_renames(&self) {
        let broken_off = self
            .read_database("the renames broken off", |database| {
                database.running_renames()
            })
            .is_some_and(|renames| !renames.is_empty());
        if !broken_off {
            return;
        }
        self.set_renaming(true);
        #[cfg(debug_assertions)]
        let working = self.working("taking back renames broken off");
        let recovered = gio::spawn_blocking(|| {
            let mut database = Database::open(&db::default_path())?;
            run::recover(&mut database, &RealFs, unix_now())
        });
        glib::spawn_future_local(glib::clone!(
            #[weak(rename_to = window)]
            self,
            async move {
                #[cfg(debug_assertions)]
                let _working = working;
                let recovered = match recovered.await {
                    Ok(Ok(recovered)) => recovered,
                    Ok(Err(e)) => {
                        glib::g_warning!("harvest", "cannot take back broken off renames: {e}");
                        Vec::new()
                    }
                    Err(_) => Vec::new(),
                };
                window.set_renaming(false);
                for one in &recovered {
                    window.toast(&recovered_text(one));
                }
                if !recovered.is_empty() {
                    window.update_undo_rename();
                    window.show_journal();
                }
                if window.imp().close_after_rename.take() {
                    window.close();
                }
            }
        ));
    }

    /// What a rename in `root`, or an undo of one, waits for: a deletion from
    /// a card, which looks for the copies by their names (D110), or an import
    /// into the same folders.
    fn rename_waits_for(&self, root: &Path) -> Option<String> {
        if self.deletion_is_running() {
            return Some(gettext("Files are being deleted from a card"));
        }
        if self.settles() {
            return Some(gettext(
                "Wait until the import or the deletion under way ends",
            ));
        }
        self.import_destination()
            .filter(|destination| rename_page::shares_files(root, destination))
            .map(|_| gettext("An import into this folder is in progress"))
    }

    /// No rename starts in the folder shown while it has to wait.
    pub(super) fn update_rename_lock(&self) {
        let page = &self.imp().rename_page;
        let root = page.root();
        page.set_waits_for(root.and_then(|root| self.rename_waits_for(&root)));
    }

    /// Shows `root` on the Rename view, with only `only` of its files when
    /// some were opened or dropped (the tour and `HARVEST_DEBUG_RENAME`).
    #[cfg(debug_assertions)]
    pub(crate) fn open_for_renaming(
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
    pub(crate) fn rename_page(&self) -> gtk::Widget {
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
    /// over the old ones, and “Undo Rename” while it is done. Undone in part,
    /// it has the files that kept their new names alone, and says why (D86).
    fn show_rename_details(&self, rename: RenameListing) {
        let imp = self.imp();
        let files = self
            .read_database("the files of the rename", |database| {
                database.files_of_rename(rename.id)
            })
            .unwrap_or_default();
        let left = left_by_undo(&rename, &files);
        let left_out = !left.is_empty();
        let files = if left_out { left } else { files };
        imp.renamed_left.set_visible(left_out);
        imp.renamed_left.set_label(&left_text(files.len()));
        imp.renamed_title.set_label(&renamed_title(&rename));
        let folder = crate::sources::display_path(Path::new(&rename.root), &glib::home_dir());
        imp.renamed_subtitle.set_label(&format!(
            "{folder} · {}",
            super::day_and_time(rename.started_at)
        ));
        while let Some(row) = imp.renamed_list.row_at_index(0) {
            imp.renamed_list.remove(&row);
        }
        for file in files.iter().take(SHOWN_FILES) {
            let row = adw::ActionRow::builder()
                .title(glib::markup_escape_text(db::file_name(&file.new_path)))
                .subtitle(glib::markup_escape_text(db::file_name(&file.old_path)))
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
        if let Some(rename) = self.listed_rename(shown) {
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
    pub(crate) fn open_paths(&self, paths: &[PathBuf]) {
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

    /// The view `name` is shown: "import", "rename" or "log".
    pub(super) fn shows_view(&self, name: &str) -> bool {
        self.imp().view_stack.visible_child_name().as_deref() == Some(name)
    }
}

/// How many files the details of a rename list.
const SHOWN_FILES: usize = 200;

/// The files that kept their new names when `rename` was undone, as the Log
/// counts them: without the comments of gThumb that went with them.
fn left_by_undo(rename: &RenameListing, files: &[FileOfRename]) -> Vec<FileOfRename> {
    if rename.state != RenameState::Undone {
        return Vec::new();
    }
    (files.iter())
        .filter(|file| file.state == RenamedState::Failed)
        .filter(|file| !is_comment(Path::new(&file.old_path)))
        .cloned()
        .collect()
}

/// The file at `path` is a comment of gThumb.
fn is_comment(path: &Path) -> bool {
    path.parent().is_some_and(is_comments)
}

/// Why so many files have their new names after the undo of a rename.
fn left_text(files: usize) -> String {
    ngettext(
        // Translators: over the files that did not get their old names back
        // when a rename was undone. Companion files are sidecars and RAW
        // files, renamed with their photo or not at all.
        "{n} file kept its new name. Since the rename it or its companion files were changed or moved, or an old name was taken.",
        "{n} files kept their new names. Since the rename they or their companion files were changed or moved, or an old name was taken.",
        count(files),
    )
    .replace("{n}", &files.to_string())
}

/// “Renamed 312 files”, or what was undone of it.
fn renamed_title(rename: &RenameListing) -> String {
    match rename.state {
        RenameState::Undone => undone_text(rename.back, rename.files),
        _ => renamed_text(rename.files),
    }
}

/// “Renamed 312 files”: the toast of a rename and the title of its details.
fn renamed_text(files: u64) -> String {
    // Translators: a toast after renaming files, and the title of the
    // details of the rename in the Log.
    ngettext("Renamed {n} file", "Renamed {n} files", count(files))
        .replace("{n}", &files.to_string())
}

/// “and 112 more”, under the files listed.
fn more_files_text(more: usize) -> String {
    let n = count(more);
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
        CannotUndo::NotDone => gettext("it was not finished"),
        CannotUndo::Newer => gettext("a later rename has moved some of its files: undo that first"),
        CannotUndo::Busy => gettext("another rename is going on there"),
        CannotUndo::Open(crate::rename::CannotOpen::Card) => {
            gettext("the folder is on the card of a camera")
        }
        CannotUndo::Open(crate::rename::CannotOpen::Io(e)) => e.to_string(),
        CannotUndo::Database(e) => database_said(e),
    }
}

fn not_undone_text(reason: &str) -> String {
    // Translators: {reason} says why a rename cannot be undone.
    gettext("The rename cannot be undone: {reason}").replace("{reason}", &system_said(&reason))
}

/// “Undid the rename of 312 files”, or of `back` of them when the others
/// were changed or moved since: the toast of an undo and the title of the
/// details of the rename.
fn undone_text(back: u64, of: u64) -> String {
    if back < of {
        // Translators: a toast after a rename was undone in part, and the
        // title of its details in the Log: the others were changed or
        // moved since.
        ngettext(
            "Undid {done} of {n} file",
            "Undid {done} of {n} files",
            count(of),
        )
        .replace("{done}", &back.to_string())
        .replace("{n}", &of.to_string())
    } else {
        // Translators: a toast after a rename was undone, and the title of
        // its details in the Log.
        ngettext(
            "Undid the rename of {n} file",
            "Undid the rename of {n} files",
            count(of),
        )
        .replace("{n}", &of.to_string())
    }
}

fn recovered_text(recovered: &Recovered) -> String {
    let folder = folder_name(&recovered.root);
    match &recovered.taken {
        Some(taken) if !taken.again => {
            // As the Log counts them.
            let left = taken.left.iter().filter(|path| !is_comment(path)).count();
            if left == 0 {
                // Translators: a toast at the start: {folder} is a folder.
                gettext("An interrupted rename in {folder} was undone")
            } else {
                // Translators: a toast at the start: {folder} is a folder, and
                // {n} files of it still have other names than before.
                ngettext(
                    "An interrupted rename in {folder} was undone, but {n} file could not be renamed back",
                    "An interrupted rename in {folder} was undone, but {n} files could not be renamed back",
                    count(left),
                )
                .replace("{n}", &left.to_string())
            }
            .replace("{folder}", &folder)
        }
        _ => {
            // Translators: a toast at the start: {folder} is a folder that is
            // not there, or cannot be written now.
            gettext("An interrupted rename in {folder} will be undone the next time Harvest starts")
                .replace("{folder}", &folder)
        }
    }
}

fn folder_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

/// The heading of the question on closing the window during a rename.
pub(super) fn stop_rename_heading() -> String {
    gettext("Stop the Rename?")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TestDir;

    #[test]
    fn the_files_left_by_an_undo_are_those_with_new_names() {
        let file = |name: &str, state| FileOfRename {
            position: 0,
            kit: 0,
            old_path: format!("/home/ala/Obrazy/{name}"),
            temp_path: String::new(),
            new_path: String::new(),
            size: 1,
            mtime_ns: 0,
            inode: 0,
            state,
        };
        let files = [
            file("a.jpg", RenamedState::Undone),
            file("b.jpg", RenamedState::Failed),
            file(".comments/b.jpg.xml", RenamedState::Failed),
        ];
        let rename = |state| RenameListing {
            id: 1,
            started_at: 0,
            root: "/home/ala/Obrazy".to_owned(),
            state,
            files: 2,
            back: 1,
        };
        let left = left_by_undo(&rename(RenameState::Undone), &files);
        assert_eq!(left, files[1..2]);
        assert!(left_by_undo(&rename(RenameState::Done), &files).is_empty());
        assert!(left_by_undo(&rename(RenameState::Undone), &files[..1]).is_empty());
        assert!(left_text(1).starts_with("1 file kept its new name."));
        assert!(left_text(3).starts_with("3 files kept their new names."));
    }

    #[test]
    fn a_rename_taken_back_at_the_start_tells_the_files_it_left() {
        let recovered = |left: &[&str], again| Recovered {
            root: PathBuf::from("/home/ala/Obrazy/2024"),
            taken: Some(TakenBack {
                back: 5,
                of: 8,
                left: left.iter().map(PathBuf::from).collect(),
                again,
            }),
        };
        assert_eq!(
            recovered_text(&recovered(&[], false)),
            "An interrupted rename in 2024 was undone"
        );
        assert_eq!(
            recovered_text(&recovered(
                &["/2024/a.JPG", "/2024/.comments/a.JPG.xml"],
                false
            )),
            "An interrupted rename in 2024 was undone, but 1 file could not be renamed back"
        );
        assert_eq!(
            recovered_text(&recovered(&["/2024/a.JPG", "/2024/b.JPG"], false)),
            "An interrupted rename in 2024 was undone, but 2 files could not be renamed back"
        );
        assert_eq!(
            recovered_text(&recovered(&["/2024/a.JPG"], true)),
            "An interrupted rename in 2024 will be undone the next time Harvest starts"
        );
    }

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
