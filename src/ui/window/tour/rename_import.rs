// SPDX-License-Identifier: GPL-3.0-or-later

//! An import waits while files are renamed and while a rename is taken back
//! (D110). A card inserted meanwhile finds each of its photos copied, under
//! one name or another, once the rename is over, and none is copied again:
//! with the import by itself on, and with one the user starts. “Finish” and
//! “Try 1 File Again” of the Log wait as well. The other way round, a
//! rename is not taken back while an import goes into its folder. Uploads
//! wait for a rename too, and for the disk with the copies, and a rename and
//! a deletion from the card wait for each other. A run of its own
//! (`tests/tour.sh`).

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering::Relaxed;

use super::deleting::Kept;
use super::queue::says;
use super::*;
use crate::sources::Source;
use crate::ui::rename_page::{LEFT, Preset};
use crate::ui::upload_group::{Status, Wait};

/// What the toast and the banner say, in each language of the tour.
const RENAMED_NOW: [&str; 2] = ["Files are being renamed", "Trwa zmiana nazw plików"];
const WAITS: [&str; 2] = [
    "Waiting for the current rename to finish",
    "Czeka na koniec trwającej zmiany nazw",
];

const IMPORTS_THERE: [&str; 2] = [
    "An import into this folder is in progress",
    "Trwa import do tego katalogu",
];

const WAIT_FOR_THE_END: [&str; 2] = [
    "Wait until the import or the deletion under way ends",
    "Trzeba poczekać na koniec trwającego importu albo usuwania",
];
const DELETED_NOW: [&str; 2] = [
    "Files are being deleted from a card",
    "Trwa usuwanie plików z karty",
];

/// The names of the files in `folder`.
fn names_in(folder: &Path) -> BTreeSet<String> {
    (fs::read_dir(folder).into_iter().flatten().flatten())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect()
}

impl Tour {
    pub(super) async fn rename_import(&self) {
        self.window_shown().await;
        let shown = until(WAIT, || self.page() == "files").await;
        let card = (self.imp().sources.borrow().iter())
            .find(|e| e.source.is_card())
            .map(|e| e.source.clone());
        if let Some(card) = card {
            self.check(shown, "the card is shown");
            self.inserted_during_a_rename(&card, true).await;
            self.inserted_during_a_rename(&card, false).await;
            self.log_waits_for_a_rename(&card).await;
            self.undone_during_an_import(&card).await;
            self.deletion_and_rename(&card).await;
            self.uploads_wait_for_a_rename(&card).await;
            self.uploads_wait_for_a_disk(&card).await;
            self.abandon_from_log(&card).await;
        } else {
            self.check(false, "the card is found");
        }
        self.finish();
    }

    /// The uploads wait while the copies are renamed, and then find each
    /// under its new name.
    async fn uploads_wait_for_a_rename(&self, card: &Source) {
        let folder = self.imported_into(card, "upload").await;
        self.rename_half(&folder).await;
        let server = var("HARVEST_TOUR_IMMICH").unwrap_or_default();
        // An account that has none of the files.
        let empty = format!("{server}/renamed-{}", std::process::id());
        self.set_server(&empty, "good-key").await;
        let import = self.window.with_database(|db| db.latest_import());
        let import = import.and_then(Result::ok).flatten().unwrap_or_default();
        self.window.upload_now(import);
        let uploading = &self.imp().uploading;
        self.expect(
            "the uploads wait for the rename",
            || (uploading.status.borrow().clone(), self.uploads()),
            |(status, states)| {
                *status == Status::Waiting(Wait::Rename) && *states == ["waiting"; 5]
            },
        )
        .await;
        // As when an undo in another folder ends before the rename.
        self.window.set_renaming(true);
        self.window.set_renaming(false);
        self.check(
            self.window.files_are_renamed(),
            "what waits for a rename waits for the last of two",
        );
        // The Log has the renames before, between the imports.
        self.window.show_view("log");
        self.back_to_the_list().await;
        let list = self.imp().journal_list.upcast_ref::<gtk::Widget>();
        let wait = crate::ui::upload_group::waiting_text(5);
        let listed = until(WAIT, || {
            let labels = find_all::<gtk::Label>(list);
            labels
                .iter()
                .any(|l| l.label() == wait.as_str() && l.is_mapped())
        })
        .await;
        self.log_read().await;
        let (one, kept) = self.one_goes(list, &empty).await;
        self.check(
            listed && one && kept,
            &format!(
                "a file that goes is counted in its row between renames: {listed} {one} {kept}"
            ),
        );
        self.window.show_view("import");
        self.rename_over().await;
        self.expect(
            "the files go once the rename is over",
            || self.uploads(),
            |states| *states == ["done"; 5],
        )
        .await;
        self.background_over("the files are uploaded").await;
        let removed = self.window.settings().set_string("immich-server", "");
        self.check(removed.is_ok(), "the server is removed");
        let _ = fs::remove_dir_all(&folder);
    }

    /// The uploads wait while the folder of the copies is away, as on a disk
    /// unplugged, and go by themselves once a disk is mounted (D91), which
    /// the monitor of the volumes tells.
    async fn uploads_wait_for_a_disk(&self, card: &Source) {
        let folder = self.imported_into(card, "disk").await;
        let away = folder.with_extension("away");
        let server = var("HARVEST_TOUR_IMMICH").unwrap_or_default();
        let empty = format!("{server}/disk-{}", std::process::id());
        let mounted = || {
            if let Some(mount) = card.mount() {
                gio::VolumeMonitor::get().emit_by_name::<()>("mount-added", &[mount]);
            }
        };
        let import = self.window.with_database(|db| db.latest_import());
        let import = import.and_then(Result::ok).flatten().unwrap_or_default();
        let settings = self.window.settings();
        let set = settings.set_string("immich-server", &format!("{empty}-without-a-key"));
        self.window.upload_now(import);
        self.background_over("a pass without a key").await;
        let asked = self.window.imp().uploading.status.borrow().clone();
        mounted();
        self.check(
            set.is_ok() && asked == Status::NoKey && !self.window.uploads_run(),
            &format!("a volume mounted does not ask for the key again: {asked:?}"),
        );
        self.set_server(&empty, "good-key").await;
        let unplugged = fs::rename(&folder, &away);
        self.window.upload_now(import);
        self.background_over("a pass without the files of the disk")
            .await;
        let states = self.uploads();
        let plugged = fs::rename(&away, &folder);
        self.check(
            unplugged.is_ok() && plugged.is_ok() && states == ["waiting"; 5],
            &format!("the uploads wait for the disk: {states:?}"),
        );
        mounted();
        self.expect(
            "the files go once the disk is back",
            || self.uploads(),
            |states| *states == ["done"; 5],
        )
        .await;
        self.background_over("the files of the disk are uploaded")
            .await;
        let removed = self.window.settings().set_string("immich-server", "");
        self.check(removed.is_ok(), "the server is removed again");
        let _ = fs::remove_dir_all(&folder);
    }

    /// The shots of `card` imported under their own names into a new
    /// folder `name`.
    pub(super) async fn imported_into(&self, card: &Source, name: &str) -> PathBuf {
        let settings = self.window.settings();
        let folder = glib::user_cache_dir()
            .join("harvest")
            .join(format!("tour-rename-import-{name}"));
        let _ = fs::remove_dir_all(&folder);
        let made = fs::create_dir_all(&folder).is_ok()
            && settings
                .set_string("destination-folder", &folder.to_string_lossy())
                .is_ok()
            && settings.set_string("path-pattern", "{name}{ext}").is_ok()
            && settings.set_boolean("auto-import", false).is_ok();
        self.window.show_view("import");
        self.insert_again(card).await;
        until(WAIT, || self.page() == "files").await;
        self.activate("win.select-all");
        self.press_start().await;
        until(WAIT, || self.page() == "summary").await;
        self.leave_summary().await;
        let names = names_in(&folder);
        self.check(
            made && names.len() == 5,
            &format!("the shots of the card are imported: {names:?}"),
        );
        folder
    }

    /// “Start Import” of the panel, with the pattern of the settings.
    async fn press_start(&self) {
        self.activate("win.import");
        let start = &self.window.import_panel().imp().start_button;
        until(WAIT, || start.is_mapped() && start.is_sensitive()).await;
        start.activate();
    }

    /// The files of `folder` are being renamed: two have their new names,
    /// and the rest wait for [`LEFT`].
    async fn rename_half(&self, folder: &Path) {
        let before = names_in(folder);
        let page = self.rename_page();
        self.window.open_for_renaming(folder.to_owned(), None);
        page.imp().preset_row.set_selected(Preset::DateTime.index());
        let ready = until(WAIT, || page.imp().rename_button.is_sensitive()).await;
        LEFT.store(3, Relaxed);
        page.activate_action("rename.run", None).ok();
        let moved = until(WAIT, || {
            LEFT.load(Relaxed) == 0 && names_in(folder) != before
        })
        .await;
        self.check(
            ready && moved && page.is_renaming(),
            &format!("the rename is half done: {:?}", names_in(folder)),
        );
    }

    /// The import asked for by `what` does not start: a toast says why.
    async fn refused_for_a_rename(&self, what: &str) {
        self.expect(
            &format!("{what} waits for the rename, and a toast says so"),
            || (self.toast_texts(), self.window.import_is_running()),
            |(toasts, running)| {
                !running && toasts.iter().any(|toast| says(Some(toast), RENAMED_NOW))
            },
        )
        .await;
        self.imp().toast_overlay.dismiss_all();
    }

    /// The rename goes on to its end, and what waited for it as well.
    async fn rename_over(&self) {
        LEFT.store(u64::MAX, Relaxed);
        until(WAIT, || !self.window.files_are_renamed()).await;
        self.background_over("the rename is over").await;
        until(WAIT, || !self.window.import_is_running()).await;
    }

    /// The card is inserted while its copies are renamed, and again while
    /// the rename is undone.
    async fn inserted_during_a_rename(&self, card: &Source, automatic: bool) {
        let what = if automatic { "by itself" } else { "by hand" };
        let folder = self.imported_into(card, &what.replace(' ', "-")).await;
        let own_names = names_in(&folder);
        let imports = self.imports();
        let settings = self.window.settings();
        self.rename_half(&folder).await;
        let set = settings.set_boolean("auto-import", automatic);
        self.inserted_and_waits(card, automatic, "a rename").await;
        self.rename_over().await;
        let renames = self.window.with_database(|db| db.renames());
        let rename = renames.and_then(Result::ok).unwrap_or_default();
        let rename = rename.first().map(|rename| (rename.id, rename.state));
        let after = names_in(&folder);
        self.check(
            set.is_ok()
                && after.len() == own_names.len()
                && after.is_disjoint(&own_names)
                && matches!(rename, Some((_, crate::db::RenameState::Done))),
            &format!("{what}: every file has its new name and no other copy: {rename:?} {after:?}"),
        );
        self.expect(
            &format!("{what}: after the rename no shot is new"),
            || (self.new_selected(), self.imports()),
            |found| *found == (0, imports),
        )
        .await;

        LEFT.store(3, Relaxed);
        let undo = rename.map(|(id, _)| id).unwrap_or_default().to_variant();
        WidgetExt::activate_action(&self.window, "win.undo-rename-id", Some(&undo)).ok();
        let half = until(WAIT, || {
            LEFT.load(Relaxed) == 0 && self.window.files_are_renamed()
        })
        .await;
        self.check(half, &format!("{what}: the rename is half undone"));
        self.inserted_and_waits(card, automatic, "an undo").await;
        self.rename_over().await;
        let back = names_in(&folder);
        self.check(
            back == own_names && self.imports() == imports,
            &format!("{what}: every file has its old name back and no other copy: {back:?}"),
        );
        let off = settings.set_boolean("auto-import", false);
        self.check(off.is_ok(), "the setting is put back");
        self.imp().toast_overlay.dismiss_all();
        let _ = fs::remove_dir_all(&folder);
    }

    /// The card, inserted during `work`, is not imported from: by itself it
    /// has a banner, by hand “Start Import” is refused.
    async fn inserted_and_waits(&self, card: &Source, automatic: bool, work: &str) {
        self.window.show_view("rename");
        self.insert_again(card).await;
        self.expect(
            &format!("a card inserted during {work} does not take the place of the Rename view"),
            || self.imp().view_stack.visible_child_name(),
            |view| view.as_deref() == Some("rename"),
        )
        .await;
        self.window.open_card(&card.path);
        if automatic {
            self.expect(
                &format!("a card inserted during {work} says what it waits for"),
                || (self.banner(), self.window.import_is_running()),
                |(banner, running)| !running && says(banner.as_ref(), WAITS),
            )
            .await;
        } else {
            until(WAIT, || self.page() == "files").await;
            self.activate("win.select-all");
            self.press_start().await;
            self.refused_for_a_rename("\"Start Import\"").await;
            self.activate("win.close-import");
        }
    }

    /// The shots selected that are not on the disk.
    fn new_selected(&self) -> usize {
        self.window.shown_list().map_or(usize::MAX, |list| {
            let selection = list.selection();
            (list.shots().iter().enumerate())
                .filter(|(i, shot)| selection.is_selected(*i) && !shot.imported())
                .count()
        })
    }

    /// A rename is not undone while an import goes into its folder, which a
    /// toast says, and is while one goes into another.
    async fn undone_during_an_import(&self, card: &Source) {
        let folder = self.imported_into(card, "undo").await;
        let own_names = names_in(&folder);
        self.rename_half(&folder).await;
        self.rename_over().await;
        self.imp().toast_overlay.dismiss_all();
        let rename = self.window.with_database(|db| db.last_rename());
        let undo = rename.and_then(Result::ok).flatten().to_variant();
        let undo = undo.as_maybe();
        self.window.show_view("import");
        self.activate("win.select-all");
        hold();
        self.start_import("counter").await;
        WidgetExt::activate_action(&self.window, "win.undo-rename-id", undo.as_ref()).ok();
        self.expect(
            "\"Undo\" waits for the import into the folder, and a toast says so",
            || {
                let old = names_in(&folder).intersection(&own_names).count();
                (self.toast_texts(), self.window.import_is_running(), old)
            },
            |(toasts, running, old)| {
                *running && *old == 0 && toasts.iter().any(|toast| says(Some(toast), IMPORTS_THERE))
            },
        )
        .await;
        go_on();
        until(WAIT, || self.page() == "summary").await;
        self.leave_summary().await;

        let other = self.imported_into(card, "undo-other").await;
        self.activate("win.select-all");
        hold();
        self.start_import("counter").await;
        WidgetExt::activate_action(&self.window, "win.undo-rename-id", undo.as_ref()).ok();
        self.expect(
            "\"Undo\" works during an import into another folder",
            || {
                let back = own_names.is_subset(&names_in(&folder));
                (self.window.import_is_running(), back)
            },
            |found| *found == (true, true),
        )
        .await;
        go_on();
        until(WAIT, || self.page() == "summary").await;
        self.leave_summary().await;
        self.imp().toast_overlay.dismiss_all();
        for folder in [folder, other] {
            let _ = fs::remove_dir_all(folder);
        }
    }

    /// The files of an import are not deleted from the card while others are
    /// renamed, and none is renamed or gets its old name back while they are
    /// deleted. What a deletion broken off took is written down after a
    /// rename of its copies, not in the middle of it.
    async fn deletion_and_rename(&self, card: &Source) {
        let kept = Kept::of(&card.path);
        let renamed = self.imported_into(card, "renamed").await;
        let import = self.window.with_database(|db| db.latest_import());
        let import = import.and_then(Result::ok).flatten().unwrap_or_default();
        let deleted = self.imported_into(card, "deleted").await;
        let gate = self.imp().journal_summary.gate_card();
        let (delete, _) = gate.buttons();
        self.rename_half(&renamed).await;
        self.open_latest().await;
        let off = || {
            let why = delete.tooltip_text().map(|why| why.to_string());
            (delete.is_mapped(), delete.is_sensitive(), why)
        };
        self.expect(
            "deleting from the card waits for the rename, and says so",
            off,
            |(shown, on, why)| *shown && !on && says(why.as_ref(), RENAMED_NOW),
        )
        .await;
        // The window is asked to close then, and stays after all.
        let stays = (self.window).connect_close_request(|_| glib::Propagation::Stop);
        self.window.imp().close_after_rename.set(true);
        self.rename_over().await;
        self.expect("and can be done after it", off, |(shown, on, why)| {
            *shown && *on && why.is_none()
        })
        .await;
        self.window.disconnect(stays);

        self.gate_keeps_the_focus(&deleted).await;

        hold();
        delete.activate();
        self.answer("delete").await;
        let runs = until(WAIT, || self.window.deletion_is_running()).await;
        self.check(runs, "the files are being deleted");
        let rename = self.window.with_database(|db| db.last_rename());
        let undo = rename.and_then(Result::ok).flatten().to_variant();
        let undo = undo.as_maybe();
        let new_names = names_in(&renamed);
        self.imp().toast_overlay.dismiss_all();
        WidgetExt::activate_action(&self.window, "win.undo-rename-id", undo.as_ref()).ok();
        self.expect(
            "\"Undo\" waits for the deletion, and a toast says so",
            || (self.toast_texts(), names_in(&renamed) == new_names),
            |(toasts, same)| *same && toasts.iter().any(|toast| says(Some(toast), DELETED_NOW)),
        )
        .await;
        let page = self.rename_page();
        self.window.open_for_renaming(renamed.clone(), None);
        page.imp().preset_row.set_selected(Preset::Original.index());
        let can = || {
            let bar = page.imp();
            let why = bar.warning_label.is_mapped();
            let why = why.then(|| bar.warning_label.label().to_string());
            (bar.rename_button.is_sensitive(), why)
        };
        self.expect("a rename waits for the deletion too", can, |(on, why)| {
            !on && says(why.as_ref(), DELETED_NOW)
        })
        .await;
        go_on();
        let over = until(WAIT, || !self.window.deletion_is_running()).await;
        self.check(over, "the deletion is over");
        self.expect("a rename can be done after it", can, |(on, why)| {
            *on && why.is_none()
        })
        .await;
        kept.put_back();

        // A deletion of the first import is broken off, and its card comes
        // while the copies get their old names back.
        LEFT.store(3, Relaxed);
        WidgetExt::activate_action(&self.window, "win.undo-rename-id", undo.as_ref()).ok();
        let half = until(WAIT, || {
            LEFT.load(Relaxed) == 0 && self.window.files_are_renamed()
        })
        .await;
        let files = || {
            let files = self.window.with_database(|db| db.files(import));
            files.and_then(Result::ok).unwrap_or_default()
        };
        let moved = (files().into_iter()).find(|f| !renamed.join(&f.target_path).exists());
        let begun = self
            .window
            .with_database(|db| db.deletion_starts(import, 1));
        let gone = moved
            .as_ref()
            .is_some_and(|file| fs::remove_file(card.path.join(&file.source_path)).is_ok());
        self.check(
            half && matches!(begun, Some(Ok(()))) && gone,
            "a deletion was broken off, and its copies are being renamed",
        );
        self.insert_again(card).await;
        pause(500).await;
        self.rename_over().await;
        let moved = moved.map(|file| file.id);
        self.expect(
            "what it took from the card is written down after the rename",
            || {
                let file = files().into_iter().find(|f| Some(f.id) == moved);
                file.map(|file| file.state)
            },
            |state| *state == Some(FileState::DeletedFromCard),
        )
        .await;
        self.background_over("the deletion is settled").await;
        slow::SETTLING_HELD.store(true, Relaxed);
        let begun = self
            .window
            .with_database(|db| db.deletion_starts(import, 1));
        self.window.settle_deletions();
        self.window.open_for_renaming(deleted.clone(), None);
        page.imp().preset_row.set_selected(Preset::DateTime.index());
        self.expect(
            "a rename waits while that is written down",
            can,
            |(on, why)| !on && says(why.as_ref(), WAIT_FOR_THE_END),
        )
        .await;
        slow::SETTLING_HELD.store(false, Relaxed);
        self.expect("and can be done once it is", can, |(on, _)| *on)
            .await;
        self.check(
            matches!(begun, Some(Ok(()))),
            "a deletion is broken off once more",
        );
        self.background_over("the deletion is settled again").await;
        kept.put_back();
        self.imp().toast_overlay.dismiss_all();
        for folder in [renamed, deleted] {
            let _ = fs::remove_dir_all(folder);
        }
    }

    /// Another look at the gate in the Log, as when the window is the active
    /// one again, leaves the keyboard focus where it was: on the button, and
    /// on the second row, also when the first says something else then. The
    /// copies are in `folder`.
    async fn gate_keeps_the_focus(&self, folder: &Path) {
        let gate = self.imp().journal_summary.gate_card();
        let (delete, _) = gate.buttons();
        let had = delete.grab_focus();
        self.window.show_gates();
        self.background_over("the gate is looked at again").await;
        let focus = RootExt::focus(&self.window);
        self.check(
            had && focus.as_ref().is_some_and(|f| *f == delete),
            &format!("the button of the gate keeps the focus: {focus:?}"),
        );

        let settings = self.window.settings();
        let set = settings.set_boolean("delete-after-upload", true);
        let mut copies = names_in(folder).into_iter();
        let mut away = Vec::new();
        for n in 1..=2 {
            let copy = folder.join(copies.next().unwrap_or_default());
            let moved = fs::rename(&copy, copy.with_extension("away"));
            self.check(moved.is_ok(), "a copy is away");
            away.push(copy);
            self.window.show_gates();
            let row = || {
                let focus = RootExt::focus(&self.window).and_downcast::<gtk::ListBoxRow>();
                focus.map(|row| (row.index(), texts(row.upcast_ref())))
            };
            self.expect(
                &format!("the gate tells {n} copies away, and the files to upload"),
                || gate.texts(),
                |texts| texts.len() == 3 && texts[0].contains(&n.to_string()),
            )
            .await;
            if n == 1 {
                let second = gate.imp().list.row_at_index(1);
                self.check(
                    second.is_some_and(|row| row.grab_focus()),
                    "the second row takes the focus",
                );
                self.window.show_gates();
                self.background_over("the gate is looked at once more")
                    .await;
            }
            self.expect(
                &format!("the second row keeps the focus, look {n}"),
                row,
                |row| matches!(row, Some((1, texts)) if texts.concat().contains("Immich")),
            )
            .await;
        }
        let back = away
            .iter()
            .all(|copy| fs::rename(copy.with_extension("away"), copy).is_ok());
        let unset = settings.set_boolean("delete-after-upload", false);
        self.check(
            set.is_ok() && unset.is_ok() && back,
            "the copies and the setting are put back",
        );
        self.window.show_gates();
        self.expect(
            "the gate is open again, and its only row has the focus of the second",
            || {
                let focus = RootExt::focus(&self.window).and_downcast::<gtk::ListBoxRow>();
                (delete.is_sensitive(), focus.map(|row| row.index()))
            },
            |(open, row)| *open && *row == Some(0),
        )
        .await;
    }

    /// “Finish” of an import that stopped and “Try 1 File Again” of one with
    /// an error, during a rename.
    async fn log_waits_for_a_rename(&self, card: &Source) {
        let folder = self.imported_into(card, "log").await;
        self.stop_an_import().await;
        self.rename_half(&folder).await;
        self.open_latest().await;
        let button = self.imp().journal_summary.resume_button();
        button.activate();
        self.refused_for_a_rename("\"Finish\"").await;
        self.rename_over().await;
        button.activate();
        let finished = until(WAIT, || {
            self.page() == "summary" && self.import_states().first() == Some(&ImportState::Finished)
        })
        .await;
        self.check(finished, "\"Finish\" works after the rename");
        self.leave_summary().await;
        let _ = fs::remove_dir_all(&folder);

        let folder = self.imported_into(card, "again").await;
        self.activate("win.select-all");
        slow::FAILING.store(1, Relaxed);
        self.start_import("counter").await;
        until(WAIT, || self.page() == "summary").await;
        slow::FAILING.store(1, Relaxed);
        self.imp().summary_page.resume_button().activate();
        until(WAIT, || {
            self.page() == "summary" && !self.imp().summary_page.resume_button().is_visible()
        })
        .await;
        self.leave_summary().await;
        self.rename_half(&folder).await;
        self.open_latest().await;
        button.activate();
        self.refused_for_a_rename("\"Try 1 File Again\"").await;
        self.rename_over().await;
        button.activate();
        let copied = until(WAIT, || {
            self.page() == "summary"
                && (self.window.with_database(|db| db.imports()))
                    .and_then(Result::ok)
                    .is_some_and(|i| i.first().is_some_and(|i| i.failed == 0 && i.copied == 5))
        })
        .await;
        self.check(copied, "\"Try 1 File Again\" works after the rename");
        self.leave_summary().await;
        let _ = fs::remove_dir_all(&folder);
    }
}
