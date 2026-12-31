// SPDX-License-Identifier: GPL-3.0-or-later

//! The tour of the Rename view (PLAN.md 4.11): its empty state and its
//! chooser, a folder of files made in the cache of the tour, the presets, a
//! pattern of one's own, the kinds and the check boxes, a conflict that
//! keeps the button off, “More Options”, a rename and its undo by the toast,
//! by the header bar and by Ctrl+Z, and a rename that was broken off taken
//! back as at a start. Every rename compares the files before and after.
//! Nothing is renamed but in the cache of the tour (`tests/tour.sh` gives
//! the program a cache of its own).

use std::cell::Cell;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::PoisonError;
use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, SystemTime};

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::glib;
use sha1::{Digest, Sha1};

use super::{SETTLE, Target, Tour, WAIT, find_all, next_frame, pause, until, write_at};
use crate::clock_shift::Shifts;
use crate::db::{Database, FileOfRename, NewRename, PlannedRename, RenamedState};
use crate::ui::rename_page::{LEFT, Level, Preset, RenamePage, choose_folder_title, comment_note};

/// The files of the folder: a photo with its RAW file and sidecar, another
/// photo, and a video, each with its own time.
const FILES: [(&str, u64); 5] = [
    ("P1021394.JPG", 0),
    ("P1021394.RW2", 0),
    ("P1021394.xmp", 0),
    ("P1021395.JPG", 60),
    ("IMG_2041.MOV", 120),
];

/// The comment of gThumb of the first photo, in `.comments` next to it.
const COMMENT: (&str, &[u8]) = (
    "P1021394.JPG.xml",
    b"<comment version=\"3.0\"><note>Hel</note></comment>",
);

/// When the first was taken: 2024-08-17 09:30:12 in the zone of the tour
/// (07:30:12 UTC).
const TAKEN: u64 = 1_723_879_812;

/// The rows of the folder: one a kit.
const KITS: usize = 3;

/// Files of the test of load in `folder`, copies of the photos and videos of
/// `card` in turn, each with a byte of its own.
fn make_files(card: &Path, folder: &Path) -> bool {
    let originals: Vec<PathBuf> = super::media_under(card).into_keys().collect();
    if originals.is_empty() || fs::create_dir_all(folder).is_err() {
        return false;
    }
    (0..STRESS_FILES).all(|n| {
        let original = &originals[n % originals.len()];
        let Some(ext) = original.extension() else {
            return false;
        };
        let path = folder.join(format!("F{n:05}.{}", ext.to_string_lossy()));
        let Ok(mut bytes) = fs::read(original) else {
            return false;
        };
        bytes.extend_from_slice(format!("{n}").as_bytes());
        let time = SystemTime::UNIX_EPOCH + Duration::from_secs(TAKEN + n as u64);
        write_at(&path, &bytes, time).is_ok()
    })
}

/// The contents and times of the files of a folder, by their names.
fn sums(folder: &Path) -> BTreeMap<String, (String, SystemTime)> {
    let mut sums = BTreeMap::new();
    let Ok(entries) = fs::read_dir(folder) else {
        return sums;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let (Ok(bytes), Ok(meta)) = (fs::read(&path), fs::metadata(&path)) else {
            continue;
        };
        let sum = crate::copy::hex(&Sha1::digest(&bytes));
        let time = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        sums.insert(
            entry.file_name().to_string_lossy().into_owned(),
            (sum, time),
        );
    }
    sums
}

/// The files the test of load renames.
const STRESS_FILES: usize = 2000;

/// Its renames and undos in a run.
const STRESS_RENAMES: usize = 3;

impl Tour {
    /// The test of load of renaming: 2000 files made of the large card are
    /// renamed and the rename undone, three times, while they are looked
    /// through; that waits for the rename, and in the end the photos on disk
    /// are the files, every file with its contents.
    pub(super) async fn stress_rename(&self) {
        self.window_shown().await;
        let shown = until(60_000, || self.page() == "files").await;
        self.check(shown, "the large card is shown");
        let Some(card) = self.window.shown_source_path() else {
            self.check(false, "the card is there");
            self.finish();
            return;
        };
        let folder = glib::user_cache_dir()
            .join("harvest")
            .join("stress-renaming");
        let _ = fs::remove_dir_all(&folder);
        let made = make_files(&card, &folder);
        self.check(made, &format!("{STRESS_FILES} files are made in the cache"));
        let before = sums(&folder);
        let page = self.rename_page();
        for n in 0..STRESS_RENAMES {
            let told = self.window.look_through_again(vec![folder.clone()]);
            let progress = || self.window.imp().browsing_progress.get();
            self.window.open_for_renaming(folder.clone(), None);
            let ready = until(120_000, || {
                self.shown_rename_rows().len() > STRESS_FILES / 2
                    && page.imp().rename_button.is_sensitive()
            })
            .await;
            self.check(
                ready,
                &format!("rename {n}: the files and their new names are shown"),
            );
            page.activate_action("rename.run", None).ok();
            let running = until(WAIT, || page.is_renaming()).await;
            let at_start = progress();
            let mut waited = true;
            while page.is_renaming() {
                waited &= progress() == at_start;
                pause(20).await;
            }
            self.check(
                running && waited,
                &format!("rename {n}: looking through waits for it"),
            );
            let done = self.renamed().await;
            let after = sums(&folder);
            self.check(
                done && after != before && contents(&after) == contents(&before),
                &format!(
                    "rename {n}: {} files with new names and the same contents",
                    after.len()
                ),
            );
            self.imp().toast_overlay.dismiss_all();
            WidgetExt::activate_action(&self.window, "win.undo-rename", None).ok();
            let back = until(120_000, || sums(&folder) == before).await;
            self.check(
                back,
                &format!("rename {n}: the undo gives every file its old name"),
            );
            let _ = told.recv().await;
            let quiet = self.window.look_through_again(vec![folder.clone()]);
            let _ = quiet.recv().await;
            self.check(
                self.disk_is_as_the_files_are(&[&folder]),
                &format!("rename {n}: after a quiet pass the photos on disk are the files"),
            );
            eprintln!("harvest: tour: stress: {} renames done", n + 1);
        }
        let _ = fs::remove_dir_all(&folder);
        pause(SETTLE).await;
        self.finish();
    }

    /// The trial of renaming on a copy of a real folder, opened by
    /// `HARVEST_DEBUG_RENAME` (`build-aux/proba-zmiany-nazw.sh --auto`): the
    /// preset “Date and Time”, a rename, its undo by the header bar and a
    /// rename again, as a person clicks them. After each of the three it
    /// writes `rename-trial-N` in the cache folder and waits until the
    /// script has read the copy and removed that file.
    pub(super) async fn rename_trial(&self) {
        self.window_shown().await;
        let at = Preset::DateTime.index();
        self.rename_page().imp().preset_row.set_selected(at);
        for (n, step) in ["the first rename", "the undo", "the second rename"]
            .into_iter()
            .enumerate()
        {
            self.imp().toast_overlay.dismiss_all();
            let done = if n == 1 {
                self.undo_in_trial().await
            } else {
                self.rename_in_trial().await
            };
            self.check(done, &format!("{step} is done"));
            let marker = glib::user_cache_dir().join(format!("rename-trial-{}", n + 1));
            if !done || fs::write(&marker, "").is_err() {
                break;
            }
            let read = until(600_000, || !marker.exists()).await;
            self.check(read, &format!("the copy is read after {step}"));
            if !read {
                break;
            }
        }
        self.finish();
    }

    fn last_rename(&self) -> Option<i64> {
        self.window
            .with_database(|db| db.last_rename())
            .and_then(Result::ok)
            .flatten()
    }

    /// Renames the files as the plan of the preset “Date and Time” says,
    /// once it is made; true when the rename is done.
    pub(super) async fn rename_in_trial(&self) -> bool {
        let page = self.rename_page();
        let pattern = Preset::DateTime.pattern().unwrap_or_default();
        let planned = until(600_000, || {
            let state = page.imp().state.borrow();
            state.plan_timer.is_none()
                && state.shown == state.planned
                && page.pattern_text() == pattern
                && page.imp().rename_button.is_sensitive()
        })
        .await;
        self.check(planned, "the plan of “Date and Time” is shown");
        let before = self.last_rename();
        let root = page.root();
        page.activate_action("rename.run", None).ok();
        // A file of another folder opened with the app meanwhile, as from
        // Files, leaves the folder of the rename shown (HARVEST_TOUR_OPEN).
        let other = std::env::var_os("HARVEST_TOUR_OPEN").map(PathBuf::from);
        if let Some(other) = &other {
            let renaming = until(WAIT, || page.is_renaming()).await;
            self.window.open_paths(std::slice::from_ref(other));
            self.check(renaming, "a file is opened during the rename");
        }
        let done = planned
            && until(600_000, || {
                !page.is_renaming() && self.last_rename().is_some_and(|id| Some(id) != before)
            })
            .await;
        if other.is_some() {
            self.background_over("the file opened is let wait").await;
            self.check(
                page.root() == root,
                &format!("the folder of the rename stays shown: {:?}", page.root()),
            );
        }
        done
    }

    /// Undoes the last rename with “Undo Last Rename”; true when it is
    /// undone and the toast says so.
    pub(super) async fn undo_in_trial(&self) -> bool {
        let button = &self.imp().undo_rename_button;
        let can = until(WAIT, || button.is_visible() && button.is_sensitive()).await;
        self.check(can, "“Undo Last Rename” can be clicked");
        button.emit_clicked();
        can && until(600_000, || {
            self.last_rename().is_none() && !self.toast_texts().is_empty()
        })
        .await
    }

    pub(super) fn rename_page(&self) -> &RenamePage {
        &self.imp().rename_page
    }

    /// What can be clicked on the Rename view, as it is now, with `shown`.
    pub(super) fn rename_targets(&self, shown: &[Target]) -> Vec<Target> {
        let mut targets = self.header_targets();
        targets.extend_from_slice(shown);
        if !self.toast_texts().is_empty() {
            targets.extend([Target::ToastUndo, Target::ToastDismiss]);
        }
        let page = self.rename_page().imp();
        let narrow = self.window.width() <= 600;
        if !narrow && self.window.width() < 1000 {
            targets.push(Target::ShowSidebar);
        }
        if page.stack.visible_child_name().as_deref() != Some("work") {
            targets.push(Target::RenameChooseFolder);
            targets.extend(self.sources_targets());
            return targets;
        }
        let state = page.state.borrow();
        let running = state.running.is_some();
        // In the sheet of a narrow window, or in the sidebar, under its
        // header bar (D82).
        let panel_shown = if narrow {
            page.sheet.is_open()
        } else {
            self.imp().split_view.shows_sidebar()
        };
        if panel_shown && !narrow {
            targets.push(Target::ChooseFolder);
        }
        if panel_shown {
            if page.panel.visible_page_tag().as_deref() == Some("more") {
                targets.extend([
                    Target::RenameBack,
                    Target::RenameCounting,
                    Target::RenameSpin,
                    Target::RenameFind,
                    Target::RenameRegex,
                    Target::RenameRemoveEmpty,
                ]);
            } else {
                targets.extend([
                    Target::RenameChange,
                    Target::RenameSubfolders,
                    Target::RenameKinds,
                    Target::RenamePreset,
                ]);
                if page.preset_row.selected() != Preset::Original.index() {
                    targets.extend([
                        Target::RenamePattern,
                        Target::RenameArrange,
                        Target::RenameMore,
                        Target::TokensLink,
                    ]);
                }
            }
        }
        // Under the sheet, or under the sidebar over it, the rest is still
        // there.
        if narrow {
            targets.push(Target::RenamePanel);
        }
        let shown_rows = self.shown_rename_rows();
        if !shown_rows.is_empty()
            && page.files_stack.visible_child_name().as_deref() != Some("reading")
        {
            targets.push(Target::RenameCheck);
            if page.files_stack.visible_child_name().as_deref() == Some("table")
                && shown_rows.iter().any(|r| !r.notes.is_empty())
            {
                targets.push(Target::RenameNote);
            }
        }
        targets.push(if running {
            Target::RenameStop
        } else {
            Target::RenameRun
        });
        targets
    }

    /// The window is narrow: a list, no notes to click.
    fn is_narrow_rename(&self) -> bool {
        let page = self.rename_page().imp();
        page.files_stack.visible_child_name().as_deref() == Some("list")
    }

    /// The rows the table or the list shows.
    pub(super) fn shown_rename_rows(&self) -> Vec<crate::ui::rename_page::RowData> {
        let page = self.rename_page().imp();
        let Some(model) = page.table.model() else {
            return Vec::new();
        };
        (0..model.n_items())
            .filter_map(|i| {
                model
                    .item(i)
                    .and_downcast::<crate::ui::rename_page::RenameRow>()
            })
            .map(|row| row.data().clone())
            .collect()
    }

    /// A button of a toast, “Undo Last Rename” or a widget of the Rename
    /// view, which [`Tour::toast_or_rename_target`] tells.
    pub(super) fn is_toast_or_renaming(&self, widget: &gtk::Widget) -> bool {
        let imp = self.imp();
        let in_toast = std::iter::successors(Some(widget.clone()), |w| w.parent())
            .any(|w| w.type_().name() == "AdwToastWidget");
        let undo = imp.undo_rename_button.upcast_ref::<gtk::Widget>();
        in_toast || widget == undo || widget.is_ancestor(undo) || self.is_of_rename_view(widget)
    }

    /// A widget of the Rename view, whose panel is in the sidebar of a
    /// window wider than 600 sp.
    fn is_of_rename_view(&self, widget: &gtk::Widget) -> bool {
        let page = &self.imp().rename_page;
        widget.is_ancestor(&**page) || widget.is_ancestor(&*page.imp().panel)
    }

    pub(super) fn toast_or_rename_target(&self, widget: &gtk::Widget) -> Option<Target> {
        let imp = self.imp();
        let undo = imp.undo_rename_button.upcast_ref::<gtk::Widget>();
        if widget == undo || widget.is_ancestor(undo) {
            return Some(Target::UndoRename);
        }
        if self.is_of_rename_view(widget) {
            return self.rename_target(widget);
        }
        let action = widget
            .dynamic_cast_ref::<gtk::Actionable>()
            .and_then(|a| a.action_name());
        Some(match action.as_deref() {
            Some("win.undo-rename-id") => Target::ToastUndo,
            Some("app.show-import" | "win.show-rename") => Target::ToastShow,
            _ => Target::ToastDismiss,
        })
    }

    /// What a widget of the Rename view is.
    pub(super) fn rename_target(&self, widget: &gtk::Widget) -> Option<Target> {
        let page = self.rename_page().imp();
        let inside = |other: &gtk::Widget| widget == other || widget.is_ancestor(other);
        let action = widget
            .dynamic_cast_ref::<gtk::Actionable>()
            .and_then(|a| a.action_name())
            .map(|a| a.to_string());
        match action.as_deref() {
            Some("win.choose-folder") if inside(page.folder_row.upcast_ref()) => {
                return Some(Target::RenameChange);
            }
            Some("win.choose-folder") => return Some(Target::RenameChooseFolder),
            Some("rename.run") => return Some(Target::RenameRun),
            Some("rename.stop") => return Some(Target::RenameStop),
            Some("rename.show-panel") => return Some(Target::RenamePanel),
            Some("navigation.push") => return Some(Target::RenameMore),
            Some("rename.show-all") => return Some(Target::RenameShowAll),
            Some("navigation.pop") => return Some(Target::RenameBack),
            _ => {}
        }
        if inside(page.filter_banner.upcast_ref()) {
            return Some(Target::RenameShowAll);
        }
        let rows: [(&gtk::Widget, Target); 13] = [
            (page.subfolders_row.upcast_ref(), Target::RenameSubfolders),
            (page.kinds.upcast_ref(), Target::RenameKinds),
            (page.preset_row.upcast_ref(), Target::RenamePreset),
            (page.pattern_row.upcast_ref(), Target::RenamePattern),
            (page.folders_row.upcast_ref(), Target::RenameArrange),
            (page.count_group.upcast_ref(), Target::RenameCounting),
            (page.start_row.upcast_ref(), Target::RenameSpin),
            (page.step_row.upcast_ref(), Target::RenameSpin),
            (page.digits_row.upcast_ref(), Target::RenameSpin),
            (page.find_row.upcast_ref(), Target::RenameFind),
            (page.replace_row.upcast_ref(), Target::RenameFind),
            (page.regex_row.upcast_ref(), Target::RenameRegex),
            (
                page.remove_empty_row.upcast_ref(),
                Target::RenameRemoveEmpty,
            ),
        ];
        for (row, target) in rows {
            if inside(row) {
                return Some(target);
            }
        }
        if widget.is::<gtk::CheckButton>() {
            return Some(Target::RenameCheck);
        }
        let in_files = inside(page.table.upcast_ref()) || inside(page.list.upcast_ref());
        if in_files && widget.is::<gtk::Button>() {
            return Some(Target::RenameNote);
        }
        None
    }

    /// The Rename view, from its empty state on.
    pub(super) async fn renaming(&self) {
        let page = self.rename_page();
        if page.imp().stack.visible_child_name().as_deref() == Some("empty") {
            let found = self
                .survey("the empty Rename view", || self.rename_targets(&[]))
                .await;
            if let Some((_, button)) = found.iter().find(|(t, _)| *t == Target::RenameChooseFolder)
            {
                button.activate();
                self.chooser("Choose Folder… of the Rename view", &choose_folder_title())
                    .await;
            }
        }
        self.rename_by_the_clock().await;
        let (folder, made) = rename_folder();
        self.check(
            made,
            "the folder to rename in is made in the cache of the tour",
        );
        let before = sums(&folder);
        self.while_a_plan_is_made().await;
        self.window.open_for_renaming(folder.clone(), None);
        let rows = until(WAIT, || self.shown_rename_rows().len() == KITS).await;
        self.check(
            rows,
            &format!(
                "{KITS} rows, a row a kit: {}",
                self.shown_rename_rows().len()
            ),
        );
        self.expect(
            "the window is named after the folder",
            || self.title(),
            |t| t == "tour-renaming",
        )
        .await;
        let found = self
            .survey("the Rename view with a folder", || self.rename_targets(&[]))
            .await;
        // The buttons of the panel work in the sidebar too.
        if let Some((_, button)) = found.iter().find(|(t, _)| *t == Target::RenameChange) {
            button.activate();
            self.chooser("Change… of the Rename view", &choose_folder_title())
                .await;
        }
        let page = self.rename_page().imp();
        self.expect(
            "the number of files is told once, on the button",
            || {
                let button = page.rename_button.label().unwrap_or_default().to_string();
                (button, page.count_label.is_visible())
            },
            // In a narrow window neither has room for it.
            |(button, beside)| {
                if self.window.width() > 600 {
                    button.contains(|c: char| c.is_ascii_digit()) != *beside
                } else {
                    !beside
                }
            },
        )
        .await;
        self.rename_panel_over_the_files().await;
        self.checks_named_by_their_files().await;
        self.window.settings().reset("clock-shifts");
        // The original names are not made of a pattern: what goes with one is
        // hidden, and an expression that cannot be read does not stop them.
        let page = self.rename_page().imp();
        let preset = page.preset_row.selected();
        let pattern = self.rename_page().pattern_text();
        page.folders_row.set_active(true);
        page.find_row.set_text("(");
        page.regex_row.set_active(true);
        page.preset_row.set_selected(Preset::Original.index());
        self.survey("the Rename view with the original names", || {
            self.rename_targets(&[])
        })
        .await;
        self.expect(
            "the original names are shown whatever is to be found and replaced",
            || page.example_label.label().to_string(),
            |example| example.contains(": P1"),
        )
        .await;
        let shown = || {
            (
                page.pattern_row.is_visible(),
                page.tokens_label.is_visible(),
                page.folders_row.is_visible(),
                page.more_row.is_visible(),
            )
        };
        let original = shown();
        page.preset_row.set_selected(preset);
        let back = self.rename_page().pattern_text();
        let kept = page.folders_row.is_active() && page.find_row.text() == "(";
        self.check(
            original == (false, false, false, false)
                && shown() == (true, true, true, true)
                && back == pattern
                && kept,
            &format!(
                "the original names hide the pattern and all that goes with it, \
                 and a preset shows it as it was: {original:?}, {back}, {kept}"
            ),
        );
        page.regex_row.set_active(false);
        page.find_row.set_text("");
        page.folders_row.set_active(false);
        self.tokens_of(&self.rename_page().imp().tokens_label).await;
        self.rename_preview().await;
        self.rename_kinds_and_checks().await;
        self.rename_conflict(&folder).await;
        self.rename_more().await;
        self.rename_and_undo(&folder, &before).await;
        self.rename_into_folders(&folder, &before).await;
        self.rename_opened(&folder).await;
        self.rename_broken_off(&folder, &before).await;
        self.rename_in_log(&folder, &before).await;
        self.rename_undone_in_part(&folder, &before).await;
        self.opened_during_a_rename(&folder, &before).await;
        self.closed_during_a_rename(&folder, &before).await;
        self.check(sums(&folder) == before, "the files are as they were");
        let _ = fs::remove_dir_all(&folder);
    }

    /// The clock of the camera is corrected while a folder is shown (D79):
    /// the new names and the dates of its photo and of the video that names
    /// it follow at once and the rows say so, the other video stays (D81);
    /// renamed, they have the names of the corrected time, and the undo
    /// takes them back.
    async fn rename_by_the_clock(&self) {
        let folder = glib::user_cache_dir().join("harvest/tour-clock");
        let made = super::var("FIXTURES")
            .map(PathBuf::from)
            .is_some_and(|from| {
                fs::create_dir_all(&folder).is_ok()
                    && [
                        ("karta/DCIM/100TEST", "P1000001.JPG"),
                        ("karta/DCIM/100TEST", "P1000003.MP4"),
                        ("film", "P1000005.MP4"),
                    ]
                    .iter()
                    .all(|(of, name)| fs::copy(from.join(of).join(name), folder.join(name)).is_ok())
            });
        self.check(made, "a photo and two videos are in a folder");
        let before = sums(&folder);
        self.window.open_for_renaming(folder.clone(), None);
        let page = self.rename_page();
        page.imp().preset_row.set_selected(Preset::DateTime.index());
        // Each with its new name and whether it says that a clock is
        // corrected, by its old name.
        let rows = || -> BTreeMap<String, (Option<String>, bool)> {
            (self.shown_rename_rows().into_iter())
                .map(|row| {
                    let notes = row.notes_text();
                    let told = ["Clock of DC-S5M2 shifted by", "Zegar DC-S5M2 przesunięty o"];
                    let told =
                        told.iter().any(|told| notes.contains(told)) && notes.contains("+00:01:30");
                    (row.old, (row.new, told))
                })
                .collect()
        };
        let are = |photo: &str, video: &str, told: bool| {
            BTreeMap::from([
                (
                    "P1000001.JPG".to_owned(),
                    (Some(format!("2026-10-25_{photo}.jpg")), told),
                ),
                (
                    "P1000003.MP4".to_owned(),
                    (Some("2026-10-25_091000.mp4".to_owned()), false),
                ),
                (
                    "P1000005.MP4".to_owned(),
                    (Some(format!("2026-10-25_{video}.mp4")), told),
                ),
            ])
        };
        self.expect("the new names are of the camera", rows, |rows| {
            *rows == are("100000", "100100", false)
        })
        .await;
        self.window.show_preferences("general");
        until(WAIT, || self.window.open_preferences().is_some()).await;
        let clock = self.window.open_preferences().and_then(|dialog| {
            let rows = dialog.imp().clock_rows.borrow();
            rows.iter()
                .find(|row| row.title().ends_with(" DC-S5M2"))
                .cloned()
        });
        self.check(
            clock.is_some(),
            "the preferences have the camera of the folder",
        );
        if let Some(clock) = &clock {
            clock.set_text("+00:01:30");
        }
        self.expect(
            "the new names of the photo and the video of the camera are by the corrected clock, and the rows say so; the other video stays",
            rows,
            |rows| *rows == are("100130", "100230", true),
        )
        .await;
        if let Some(dialog) = self.window.visible_dialog() {
            dialog.close();
        }
        until(WAIT, || self.window.visible_dialog().is_none()).await;
        let ready = until(WAIT, || page.imp().rename_button.is_sensitive()).await;
        page.activate_action("rename.run", None).ok();
        let done = self.renamed().await;
        let after = sums(&folder);
        let names: Vec<&String> = after.keys().collect();
        self.check(
            ready
                && done
                && names
                    == [
                        "2026-10-25_091000.mp4",
                        "2026-10-25_100130.jpg",
                        "2026-10-25_100230.mp4",
                    ]
                && contents(&after) == contents(&before),
            &format!("the files have those names and the same contents: {names:?}"),
        );
        self.background_over("the undo").await;
        WidgetExt::activate_action(&self.window, "win.undo-rename", None).ok();
        let back = until(WAIT, || sums(&folder) == before).await;
        self.check(back, "the undo gives them their old names");
        self.window.settings().reset("clock-shifts");
        self.expect("the new names are of the camera again", rows, |rows| {
            *rows == are("100000", "100100", false)
        })
        .await;
        self.imp().toast_overlay.dismiss_all();
        let _ = fs::remove_dir_all(&folder);
    }

    /// A file opened with the app while files are renamed leaves the folder
    /// of the rename shown; then the rename is undone.
    async fn opened_during_a_rename(
        &self,
        folder: &Path,
        before: &BTreeMap<String, (String, SystemTime)>,
    ) {
        let page = self.rename_page();
        self.imp().toast_overlay.dismiss_all();
        let ready = until(WAIT, || page.imp().rename_button.is_sensitive()).await;
        let one = (fs::read_dir(folder).ok())
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .find(|p| p.is_file());
        LEFT.store(0, Relaxed);
        page.activate_action("rename.run", None).ok();
        let running = until(WAIT, || page.is_renaming()).await;
        if let Some(one) = &one {
            self.window.open_paths(std::slice::from_ref(one));
        }
        let asks = glib::future_with_timeout(Duration::from_millis(500), page.choose_folder());
        let left_alone = asks.await.is_ok();
        self.check(
            left_alone,
            "no other folder can be chosen while files are renamed",
        );
        LEFT.store(u64::MAX, Relaxed);
        let done = self.renamed().await;
        self.background_over("the rename is undone").await;
        let rows = until(WAIT, || self.shown_rename_rows().len() == KITS).await;
        self.check(
            ready && one.is_some() && running && done && rows,
            &format!(
                "a file opened during a rename leaves its folder shown: {} rows",
                self.shown_rename_rows().len()
            ),
        );
        self.imp().toast_overlay.dismiss_all();
        WidgetExt::activate_action(&self.window, "win.undo-rename", None).ok();
        let back = until(WAIT, || sums(folder) == *before).await;
        self.check(back, "and the rename is undone");
        self.background_over("the tour goes on").await;
    }

    /// Closing the window during a rename asks first, as during an import
    /// (D75); “Keep Renaming”, which Escape and Enter choose, lets it go on.
    /// During its undo, which cannot be stopped, the window waits for it
    /// without asking.
    async fn closed_during_a_rename(
        &self,
        folder: &Path,
        before: &BTreeMap<String, (String, SystemTime)>,
    ) {
        let page = self.rename_page();
        self.imp().toast_overlay.dismiss_all();
        let ready = until(WAIT, || page.imp().rename_button.is_sensitive()).await;
        LEFT.store(0, Relaxed);
        page.activate_action("rename.run", None).ok();
        let running = until(WAIT, || page.is_renaming()).await;
        self.window.close();
        let asked = self.stop_question().await;
        let as_asked = asked.as_ref().is_some_and(|d| {
            d.heading().as_deref() == Some(super::super::renaming::stop_rename_heading().as_str())
                && d.default_response().as_deref() == Some("keep")
                && d.close_response() == "keep"
        });
        self.check(
            ready && running && as_asked && self.window.is_visible(),
            "closing the window during a rename asks first, as during an import",
        );
        if let Some(dialog) = asked {
            dialog.close();
            until(WAIT, || self.window.visible_dialog().is_none()).await;
        }
        self.check(
            page.is_renaming(),
            "the rename goes on after \"Keep Renaming\"",
        );
        LEFT.store(u64::MAX, Relaxed);
        let done = self.renamed().await;
        self.background_over("the rename ends").await;
        self.imp().toast_overlay.dismiss_all();
        LEFT.store(0, Relaxed);
        WidgetExt::activate_action(&self.window, "win.undo-rename", None).ok();
        let undoing = until(WAIT, || self.window.files_are_renamed()).await;
        self.window.close();
        pause(SETTLE).await;
        self.check(
            undoing && self.window.is_visible() && self.window.visible_dialog().is_none(),
            "closing the window during an undo waits for it, without asking",
        );
        // The tour goes on: the window is not to close after it.
        let closes = self.window.imp().close_after_rename.replace(false);
        LEFT.store(u64::MAX, Relaxed);
        let back = until(WAIT, || sums(folder) == *before).await;
        self.check(
            done && back && closes,
            "it ends, and is undone; the window was to close then",
        );
        self.background_over("the tour goes on").await;
    }

    /// Each check box of the table is named by the file of its row.
    async fn checks_named_by_their_files(&self) {
        // The table in a wide window, the list in a narrow one.
        let page = self.rename_page().imp();
        let seen = || {
            let files: Vec<String> = (self.shown_rename_rows().into_iter())
                .map(|row| row.old)
                .collect();
            let checks: Vec<gtk::CheckButton> = [page.table.upcast_ref(), page.list.upcast_ref()]
                .into_iter()
                .flat_map(find_all::<gtk::CheckButton>)
                .filter(|c| c.is_mapped())
                .collect();
            // One check box for one file: none keeps the name of another row.
            let named = (files.iter())
                .filter(|file| {
                    let labels = [format!("Rename {file}"), format!("Zmień nazwę {file}")];
                    let is_named = |check: &&gtk::CheckButton| {
                        let label = gtk::AccessibleProperty::Label;
                        labels
                            .iter()
                            .any(|l| super::accessible_is(*check, label, l))
                    };
                    checks.iter().filter(is_named).count() == 1
                })
                .count();
            (checks.len(), named, files)
        };
        self.expect(
            "each check box of the table is named by its file",
            seen,
            |(checks, named, _)| *checks > 0 && named == checks,
        )
        .await;
    }

    /// The photo in the conflict has a note of each level, in the table and
    /// in the list: each has its own color, and a screen reader reads them
    /// as one text.
    async fn notes_in_their_colors(&self) {
        let page = self.rename_page().imp();
        let seen = || {
            let boxes = [page.table.upcast_ref(), page.list.upcast_ref()]
                .into_iter()
                .flat_map(find_all::<adw::WrapBox>);
            boxes
                .map(|notes| {
                    let labels: Vec<(String, Vec<&str>)> =
                        find_all::<gtk::Label>(notes.upcast_ref())
                            .iter()
                            .map(|label| {
                                let colors = ["dimmed", "warning", "error"]
                                    .into_iter()
                                    .filter(|class| label.has_css_class(class))
                                    .collect();
                                (label.label().to_string(), colors)
                            })
                            .collect();
                    let texts: Vec<&str> = labels.iter().map(|(text, _)| text.as_str()).collect();
                    let read = super::accessible_is(
                        notes.upcast_ref::<gtk::Widget>(),
                        gtk::AccessibleProperty::Label,
                        &texts.join(" "),
                    );
                    (labels, read)
                })
                .collect::<Vec<_>>()
        };
        let is_of = |(text, colors): &(String, Vec<&str>), starts: [&str; 2], color: &str| {
            starts.iter().any(|start| text.starts_with(start)) && *colors == [color]
        };
        self.expect(
            "each note of the photo in the conflict has its own color",
            seen,
            |rows| {
                rows.iter().all(|(_, read)| *read)
                    && rows.iter().any(|(labels, _)| match labels.as_slice() {
                        [error, warning, quiet] => {
                            let exists = ["A file with this name", "Plik o\u{a0}tej nazwie"];
                            is_of(error, exists, "error")
                                && is_of(
                                    warning,
                                    ["date of the file", "data z\u{a0}pliku"],
                                    "warning",
                                )
                                && is_of(quiet, ["+ RW2", "+ RW2"], "dimmed")
                        }
                        _ => false,
                    })
            },
        )
        .await;
    }

    /// Returns while the plan of the folder shown is being made, for a
    /// clock that was corrected: what is opened then is another folder, and
    /// that plan is not to be shown in it.
    #[allow(
        clippy::await_holding_lock,
        reason = "the plan on its thread waits for it; the main loop takes it for a plan made"
    )]
    async fn while_a_plan_is_made(&self) {
        let page = self.rename_page().imp();
        let looked = page.state.borrow().looked.clone();
        // The plan cannot be ready before it is seen here.
        let held = looked
            .as_ref()
            .map(|looked| looked.lock().unwrap_or_else(PoisonError::into_inner));
        let planned = page.state.borrow().planned;
        let settings = self.window.settings().clone();
        Shifts::new([("X100V".to_owned(), 1)]).save(&settings);
        let made = until(WAIT, || {
            let state = page.state.borrow();
            state.planned > planned && state.plan_timer.is_none() && state.shown != state.planned
        })
        .await;
        drop(held);
        self.check(made, "a plan of the folder before is being made");
    }

    /// The question asked on closing the window, once it is shown.
    async fn stop_question(&self) -> Option<adw::AlertDialog> {
        let dialog =
            || (self.window.visible_dialog()).and_then(|d| d.downcast::<adw::AlertDialog>().ok());
        until(WAIT, || dialog().is_some()).await;
        dialog()
    }

    /// A rename stopped on closing the window (D75): the files renamed so
    /// far get their old names back, the comment of gThumb with its photo,
    /// and the window closes then. A run of its own (`tests/tour.sh`), as
    /// the window is gone after it.
    pub(super) async fn rename_close(&self) {
        self.window_shown().await;
        let (folder, made) = rename_folder();
        let before = sums(&folder);
        self.window.open_for_renaming(folder.clone(), None);
        let rows = until(WAIT, || self.shown_rename_rows().len() == KITS).await;
        let page = self.rename_page();
        let ready = until(WAIT, || page.imp().rename_button.is_sensitive()).await;
        LEFT.store(2, Relaxed);
        page.activate_action("rename.run", None).ok();
        let moved = until(WAIT, || LEFT.load(Relaxed) == 0 && sums(&folder) != before).await;
        self.window.close();
        // As its button does: the response, with the response as its detail.
        let stop = self.stop_question().await;
        if let Some(dialog) = &stop {
            dialog.emit_by_name_with_details::<()>(
                "response",
                glib::Quark::from_str("stop"),
                &[&"stop"],
            );
            dialog.close();
        }
        LEFT.store(u64::MAX, Relaxed);
        let closed = until(WAIT, || !self.window.is_visible()).await;
        let back = sums(&folder) == before && comment_with_photo(&folder, &before);
        self.check(
            made && rows && ready && moved && stop.is_some() && closed && back,
            &format!(
                "\"Stop and Close\" during a rename gives the files their old names back and closes the window: {made} {rows} {ready} {moved} {} {closed} {back}",
                stop.is_some()
            ),
        );
        let _ = fs::remove_dir_all(&folder);
        self.finish();
    }

    /// The new names as the presets give them, and a pattern of one's own.
    async fn rename_preview(&self) {
        let page = self.rename_page().imp();
        let names = || {
            let mut names: Vec<String> = (self.shown_rename_rows().iter())
                .filter_map(|r| r.new.clone())
                .collect();
            names.sort();
            names
        };
        page.preset_row.set_selected(Preset::DateTime.index());
        let local = glib::DateTime::from_unix_local(TAKEN as i64)
            .ok()
            .and_then(|t| t.format("%Y-%m-%d_%H%M%S").ok())
            .map(|t| t.to_string())
            .unwrap_or_default();
        let shown = until(WAIT, || names().iter().any(|n| n.starts_with(&local))).await;
        self.check(
            shown
                && names()
                    .iter()
                    .all(|n| n.ends_with(".jpg") || n.ends_with(".mov")),
            &format!("the date and time of each file name it: {:?}", names()),
        );
        // When it was taken: the day as the Log has it, the time with
        // seconds by the clock of GNOME (D68); here from the time of the
        // file, so with “~”.
        let taken = glib::DateTime::from_unix_local(TAKEN as i64)
            .ok()
            .and_then(|t| t.format("%Y:%m:%d %H:%M:%S").ok())
            .and_then(|t| crate::dates::LocalTime::from_exif(&t, None));
        let date = self
            .shown_rename_rows()
            .into_iter()
            .find(|r| r.old == "P1021394.JPG")
            .map(|r| r.date);
        let told = taken
            .as_ref()
            .map(|t| format!("~{}", super::super::clock::taken_text(t)));
        self.check(
            date.is_some() && date == told,
            &format!("the row tells when the photo was taken: {date:?}"),
        );
        let notes: Vec<String> = self
            .shown_rename_rows()
            .iter()
            .map(|r| r.notes_text())
            .collect();
        self.check(
            notes
                .iter()
                .any(|n| n.contains("RW2") && n.contains("xmp") && n.contains(&comment_note())),
            &format!(
                "the RAW file, the sidecar and the comment of gThumb go with their photo: {notes:?}"
            ),
        );
        self.rename_page()
            .set_pattern_text("{name}-{counter|3:4}{ext|lower}");
        // The counter goes on from the imports of the tour.
        let own = until(WAIT, || {
            names()
                .iter()
                .any(|n| n.starts_with("P1021394-") && n.ends_with(".jpg"))
        })
        .await;
        self.check(
            own && page.preset_row.selected() == Preset::Own.index(),
            &format!("a pattern typed is one's own: {:?}", names()),
        );
        page.preset_row.set_selected(Preset::DateTime.index());
        until(WAIT, || names().iter().all(|n| n.starts_with(&local[..4]))).await;
    }

    /// Only the videos, then all; a file taken off and back.
    async fn rename_kinds_and_checks(&self) {
        let page = self.rename_page().imp();
        page.kinds.set_active_name(Some("videos"));
        let videos = until(WAIT, || self.shown_rename_rows().len() == 1).await;
        self.check(videos, "only the video is shown with Videos");
        page.kinds.set_active_name(Some("all"));
        until(WAIT, || self.shown_rename_rows().len() == KITS).await;
        let moves = || {
            let state = page.state.borrow();
            state.plan.as_ref().map_or(0, |plan| plan.moves.len())
        };
        // The five files and the comment of gThumb.
        let all = until(WAIT, || moves() == 6).await;
        self.check(
            all,
            &format!("all six files are to be renamed: {}", moves()),
        );
        let files = if self.is_narrow_rename() {
            page.list.upcast_ref::<gtk::Widget>()
        } else {
            page.table.upcast_ref()
        };
        let checks = find_all::<gtk::CheckButton>(files);
        if let Some(first) = checks.iter().find(|c| c.is_mapped()) {
            first.set_active(false);
            let fewer = until(WAIT, || moves() < 6).await;
            self.check(
                fewer,
                &format!("a file taken off is not renamed: {}", moves()),
            );
            first.set_active(true);
            until(WAIT, || moves() == 6).await;
        } else {
            self.check(false, "each row has a check box");
        }
    }

    /// A file that stays has the new name of one: nothing can be renamed.
    async fn rename_conflict(&self, folder: &Path) {
        let page = self.rename_page();
        let rows = self.shown_rename_rows();
        let Some(new) = rows.iter().find_map(|r| r.new.clone()) else {
            self.check(false, "a row has a new name");
            return;
        };
        let stem = new.rsplit_once('.').map_or(new.as_str(), |(stem, _)| stem);
        let other = folder.join(format!("{stem}.txt"));
        self.check(
            fs::write(&other, "in the way").is_ok(),
            "a file is in the way",
        );
        page.look_again();
        let blocked = until(WAIT, || {
            page.imp().warning_box.is_visible() && !page.imp().rename_button.is_sensitive()
        })
        .await;
        self.check(
            blocked,
            "a conflict keeps the button off and is told in the bar",
        );
        self.notes_in_their_colors().await;
        // On one line or cut, once it has its width.
        let warning = &page.imp().warning_label;
        let bar = || {
            let laid = warning.is_mapped() && warning.width() > 0;
            let count = page.imp().count_label.label().to_string();
            (
                laid,
                warning.layout().is_ellipsized(),
                warning.label().to_string(),
                count,
            )
        };
        self.expect(
            "the bar tells the conflict on one line and the files alone",
            bar,
            |(laid, cut, _, count)| *laid && !cut && !count.contains('·'),
        )
        .await;
        let found = self
            .survey("the Rename view with a conflict", || {
                self.rename_targets(&[])
            })
            .await;
        let error = |widget: &gtk::Widget| {
            find_all::<gtk::Label>(widget)
                .iter()
                .any(|l| l.has_css_class("error"))
        };
        let note = found
            .iter()
            .find(|(t, w)| *t == Target::RenameNote && error(w));
        if let Some((_, note)) = note {
            note.activate();
            self.expect(
                "a click on the note shows only the files with it",
                || {
                    (
                        self.shown_rename_rows().len(),
                        page.imp().filter_banner.is_revealed(),
                    )
                },
                |(rows, banner)| *rows == 1 && *banner,
            )
            .await;
            // With More Options open, each key takes one button still.
            page.imp().panel.push_by_tag("more");
            let more = until(WAIT, || {
                page.imp().panel.visible_page_tag().as_deref() == Some("more")
            })
            .await;
            self.check(more, "More Options opens over only the conflict");
            self.check_mnemonics(
                "More Options with only the conflict",
                self.window.upcast_ref(),
            );
            page.imp().panel.pop();
            self.survey("the Rename view with only the conflict", || {
                self.rename_targets(&[Target::RenameShowAll])
            })
            .await;
            page.select_all(false);
            let off = page.imp().state.borrow().selected.clone();
            page.activate_action("rename.show-all", None).ok();
            until(WAIT, || self.shown_rename_rows().len() == KITS).await;
            self.check(
                off.into_values().collect::<Vec<_>>() == [false],
                "\"Deselect All\" leaves the rows the filter hides",
            );
            page.select_all(true);
            until(WAIT, || page.imp().warning_box.is_visible()).await;
            page.show_only(Level::Error);
            page.look_again();
            self.expect(
                "looked through again, the folder has all its rows and no banner",
                || {
                    let banner = page.imp().filter_banner.is_revealed();
                    (self.shown_rename_rows().len(), banner)
                },
                |found| *found == (KITS, false),
            )
            .await;
        } else if !self.is_narrow_rename() {
            self.check(false, "the conflict has a note to click");
        }
        let _ = fs::remove_file(&other);
        page.look_again();
        let free = until(WAIT, || page.imp().rename_button.is_sensitive()).await;
        self.check(free, "without it the files can be renamed");
    }

    /// In a window between 600 and 1000 sp the settings are in the sidebar
    /// over the files, which its button shows (D82).
    async fn rename_panel_over_the_files(&self) {
        let (width, height) = self.window.default_size();
        if self.window.width() < 1000 {
            return;
        }
        let split = &self.imp().split_view;
        let panel = &self.rename_page().imp().panel;
        self.window.set_default_size(800, height);
        self.expect(
            "at 800 px the settings of the Rename view hide",
            || (split.is_collapsed(), panel.is_mapped()),
            |(collapsed, shown)| *collapsed && !*shown,
        )
        .await;
        let found = self
            .survey("the Rename view at 800 px", || self.rename_targets(&[]))
            .await;
        if let Some((_, button)) = found.iter().find(|(t, _)| *t == Target::ShowSidebar) {
            button.activate();
        }
        self.expect(
            "the button of the sidebar shows them",
            || panel.is_mapped(),
            |shown| *shown,
        )
        .await;
        self.survey("the settings over the files", || self.rename_targets(&[]))
            .await;
        split.set_show_sidebar(false);
        self.window.set_default_size(width, height);
        self.expect(
            "in the wide window they are beside the files again",
            || (split.is_collapsed(), panel.is_mapped()),
            |(collapsed, shown)| !*collapsed && *shown,
        )
        .await;
    }

    /// “More Options”, and back.
    async fn rename_more(&self) {
        let page = self.rename_page().imp();
        let narrow = self.window.width() <= 600;
        if narrow {
            self.rename_page()
                .activate_action("rename.show-panel", None)
                .ok();
            self.expect(
                "in a narrow window the panel of the Rename view takes the focus, so Escape \
                 closes it",
                || {
                    RootExt::focus(&self.window)
                        .map(|f| (f.type_().name(), f.is_ancestor(&*page.panel)))
                },
                |f| f.is_some_and(|(_, inside)| inside),
            )
            .await;
        }
        let found = self
            .survey("the panel of the Rename view", || self.rename_targets(&[]))
            .await;
        if let Some((_, row)) = found.iter().find(|(t, _)| *t == Target::RenameMore) {
            row.activate();
        }
        let more = until(WAIT, || {
            page.panel.visible_page_tag().as_deref() == Some("more")
        })
        .await;
        self.check(more, "More Options opens");
        self.survey("More Options", || self.rename_targets(&[]))
            .await;
        self.check_mnemonics("More Options", self.window.upcast_ref());
        let before = page.count_group.active_name();
        let starts = ["on", "folder", "day"].map(|count| {
            page.count_group.set_active_name(Some(count));
            page.start_row.is_sensitive()
        });
        page.count_group.set_active_name(before.as_deref());
        self.check(
            starts == [false, true, true],
            &format!("only a counter that begins anew has a start: {starts:?}"),
        );
        until(WAIT, || page.rename_button.is_sensitive()).await;
        page.panel.pop();
        let back = until(WAIT, || {
            page.panel.visible_page_tag().as_deref() == Some("options")
        })
        .await;
        self.check(back, "More Options goes back");
        self.long_pattern().await;
        if narrow {
            page.sheet.set_open(false);
            self.expect(
                "the panel of the Rename view closes",
                || page.panel.is_mapped(),
                |shown| !*shown,
            )
            .await;
        }
    }

    /// A pattern changed: the button waits for the files to be shown with it.
    /// A long one goes on to the next line, all of it in its row.
    async fn long_pattern(&self) {
        let page = self.rename_page();
        let imp = page.imp();
        let (pattern, preset) = (page.pattern_text(), imp.preset_row.selected());
        let names = || -> Vec<Option<String>> {
            self.shown_rename_rows()
                .into_iter()
                .map(|r| r.new)
                .collect()
        };
        let before = names();
        let could = imp.rename_button.is_sensitive();
        page.set_pattern_text("{YYYY}-{MM}-{DD}_{HH}{mm}{ss}_{name}{ext|lower}");
        // The plan shown is not that of the pattern any more.
        self.check(
            could && !imp.rename_button.is_sensitive(),
            "the button waits for the files to be shown with the new pattern",
        );
        let view = &imp.pattern_view;
        let end = || {
            let end = view.iter_location(&view.buffer().end_iter());
            let row = imp.pattern_row.width();
            (
                end.x(),
                end.y(),
                end.width(),
                end.height(),
                row,
                view.height(),
            )
        };
        self.expect(
            "a long pattern wraps in its row: where it ends, the row, the height",
            end,
            |(x, y, width, height, row, view)| *y > 0 && y + height <= *view && x + width <= *row,
        )
        .await;
        page.set_pattern_text(&pattern);
        imp.preset_row.set_selected(preset);
        // The table has the names of the pattern again.
        let back = until(WAIT, || names() == before).await;
        self.check(back, "the pattern before is back");
    }

    /// Waits for a rename to end; its toast is there then.
    async fn renamed(&self) -> bool {
        let page = self.rename_page();
        until(WAIT, || {
            !page.is_renaming() && !self.toast_texts().is_empty()
        })
        .await
    }

    /// A rename, undone by the toast, by the header bar and by Ctrl+Z.
    async fn rename_and_undo(
        &self,
        folder: &Path,
        before: &BTreeMap<String, (String, SystemTime)>,
    ) {
        let page = self.rename_page();
        for undo in ["toast", "header bar", "Ctrl+Z"] {
            self.imp().toast_overlay.dismiss_all();
            let ready = until(WAIT, || page.imp().rename_button.is_sensitive()).await;
            self.check(ready, "the files can be renamed");
            page.activate_action("rename.run", None).ok();
            let done = self.renamed().await;
            let after = sums(folder);
            self.check(
                done && after != *before && contents(&after) == contents(before),
                &format!(
                    "the files have new names and the same contents: {:?}",
                    after.keys()
                ),
            );
            self.check(
                comment_with_photo(folder, before),
                "the comment of gThumb has the new name of its photo",
            );
            // The toast of the rename, with its Undo: one of an undo before
            // may still be shown first.
            let toast = || {
                let undo = find_all::<gtk::Button>(self.imp().toast_overlay.upcast_ref())
                    .iter()
                    .any(|b| b.action_name().as_deref() == Some("win.undo-rename-id"));
                (self.toast_texts(), undo)
            };
            self.expect(
                "a toast says that 5 files were renamed, without the comment that went with them",
                toast,
                |(texts, undo)| *undo && texts.iter().any(|t| t.contains('5')),
            )
            .await;
            let header = self.imp().undo_rename_button.is_visible();
            self.check(header, "the header bar can undo the last rename");
            if undo == "toast" {
                // The folder is read again first.
                let rows = until(WAIT, || self.shown_rename_rows().len() == KITS).await;
                self.check(rows, "the folder is read again");
                let button = &page.imp().rename_button;
                self.expect(
                    "with nothing to rename the button is off, without a number",
                    || {
                        (
                            button.is_sensitive(),
                            button.label().unwrap_or_default().to_string(),
                        )
                    },
                    |(on, label)| !on && !label.chars().any(|c| c.is_ascii_digit()),
                )
                .await;
                self.survey("the Rename view after a rename", || {
                    self.rename_targets(&[Target::UndoRename])
                })
                .await;
            }
            match undo {
                "toast" => {
                    let button = find_all::<gtk::Button>(self.imp().toast_overlay.upcast_ref())
                        .into_iter()
                        .find(|b| b.action_name().as_deref() == Some("win.undo-rename-id"));
                    self.check(button.is_some(), "the toast has Undo");
                    if let Some(button) = button {
                        button.activate();
                    }
                }
                "header bar" => {
                    self.header_bar_has_room().await;
                    self.fits_at_every_size("rename with files").await;
                    self.imp().undo_rename_button.activate();
                }
                _ => {
                    let keys = self
                        .window
                        .application()
                        .map(|app| app.accels_for_action("win.undo-rename"))
                        .unwrap_or_default();
                    self.check(
                        keys.iter().any(|k| k == "<Control>z"),
                        &format!("Ctrl+Z undoes the last rename: {keys:?}"),
                    );
                    // In the pattern, Ctrl+Z is the field's own: the rename
                    // stays. The field has no typing to undo meanwhile.
                    let row = page.imp().pattern_view.get();
                    row.buffer().set_enable_undo(false);
                    let focused = row.grab_focus();
                    let state = format!(
                        "mapped {} sensitive {} focusable {}",
                        row.is_mapped(),
                        row.is_sensitive(),
                        row.is_focusable()
                    );
                    WidgetExt::activate_action(&self.window, "win.undo-rename", None).ok();
                    let undone = until(2_000, || sums(folder) == *before).await;
                    self.check(
                        focused && !undone,
                        &format!(
                            "Ctrl+Z in the pattern undoes no rename: focused {focused} ({state}), \
                             undone {undone}, focus {:?}",
                            RootExt::focus(&self.window).map(|f| f.type_().name())
                        ),
                    );
                    row.buffer().set_enable_undo(true);
                    RootExt::set_focus(&self.window, None::<&gtk::Widget>);
                    WidgetExt::activate_action(&self.window, "win.undo-rename", None).ok();
                }
            }
            let back = until(WAIT, || sums(folder) == *before).await;
            self.check(back, &format!("the {undo} undoes the rename"));
            self.check(
                comment_with_photo(folder, before),
                &format!("the {undo} gives the comment of gThumb its old name"),
            );
            until(WAIT, || self.shown_rename_rows().len() == KITS).await;
            self.background_over("the next rename").await;
        }
        self.imp().toast_overlay.dismiss_all();
    }

    /// With “Undo Last Rename” in the header bar, what is in it stands side
    /// by side at every width of the window: nothing covers another thing.
    /// Then the window has its size again.
    async fn header_bar_has_room(&self) {
        let imp = self.imp();
        // With the shadow on X11, as it is set back.
        let (width, height) = self.window.default_size();
        let shadow = width - self.window.width();
        let bar = imp
            .undo_rename_button
            .ancestor(adw::HeaderBar::static_type());
        let Some(bar) = bar else {
            self.check(false, "the header bar has the undo of a rename");
            return;
        };
        // From where to where each of them is, by its text or its icon.
        let parts = || -> Vec<(i32, i32, String)> {
            let mut parts: Vec<(i32, i32, String)> = Vec::new();
            let mut add = |widget: &gtk::Widget, name: String| {
                if let Some(at) = widget.compute_bounds(&bar).filter(|_| widget.is_mapped()) {
                    let from = at.x().round() as i32;
                    parts.push((from, from + at.width().round() as i32, name));
                }
            };
            for label in find_all::<gtk::Label>(&bar) {
                if !label.label().is_empty() {
                    add(label.upcast_ref(), label.label().to_string());
                }
            }
            for image in find_all::<gtk::Image>(&bar) {
                add(
                    image.upcast_ref(),
                    image.icon_name().unwrap_or_default().to_string(),
                );
            }
            parts.sort();
            parts
        };
        for wide in [1200, 900, 760, 700, 660, 620, 610, 500, 370] {
            self.window.set_default_size(wide, height);
            next_frame(&self.window).await;
            self.expect(
                &format!("the parts of the header bar are side by side, {wide} px wide"),
                || {
                    (
                        self.window.width(),
                        imp.undo_rename_button.is_mapped(),
                        parts(),
                    )
                },
                |(now, undo, parts)| {
                    // The width asked for, not one on its way there: asked
                    // for another meanwhile, the window would not take it.
                    *now == wide - shadow
                        && *undo
                        && parts.windows(2).all(|two| two[0].1 <= two[1].0)
                },
            )
            .await;
        }
        self.window.set_default_size(width, height);
        next_frame(&self.window).await;
    }

    /// “Arrange Folders Too”: the files go to a folder of their year, and
    /// back with the undo; the folder made for them goes then too.
    async fn rename_into_folders(
        &self,
        folder: &Path,
        before: &BTreeMap<String, (String, SystemTime)>,
    ) {
        let page = self.rename_page();
        let imp = page.imp();
        page.set_pattern_text("{YYYY}/{name}{ext|lower}");
        imp.folders_row.set_active(true);
        let year = glib::DateTime::from_unix_local(TAKEN as i64)
            .map(|t| t.year().to_string())
            .unwrap_or_default();
        let arranged = until(WAIT, || {
            let rows = self.shown_rename_rows();
            rows.iter().all(|r| {
                r.new
                    .as_ref()
                    .is_some_and(|n| n.starts_with(&format!("{year}/")))
            })
        })
        .await;
        self.check(
            arranged,
            &format!("the new names are in a folder of the year {year}"),
        );
        self.imp().toast_overlay.dismiss_all();
        until(WAIT, || imp.rename_button.is_sensitive()).await;
        page.activate_action("rename.run", None).ok();
        self.renamed().await;
        let moved = folder.join(&year);
        self.check(
            sums(folder).is_empty() && contents(&sums(&moved)) == contents(before),
            &format!(
                "the files went to the folder {year}: {:?}",
                sums(&moved).keys()
            ),
        );
        self.check(
            comment_with_photo(&moved, before),
            "the comment of gThumb went with its photo to its folder of comments",
        );
        WidgetExt::activate_action(&self.window, "win.undo-rename", None).ok();
        let back = until(WAIT, || sums(folder) == *before && !moved.exists()).await;
        self.check(back, "the undo brings them back and takes the folder away");
        self.check(
            comment_with_photo(folder, before),
            "the undo brings the comment of gThumb back",
        );
        self.background_over("the folders are left as they are")
            .await;
        imp.folders_row.set_active(false);
        imp.preset_row.set_selected(Preset::DateTime.index());
        until(WAIT, || {
            self.shown_rename_rows()
                .iter()
                .all(|r| r.new.as_ref().is_none_or(|n| !n.contains('/')))
        })
        .await;
        self.background_over("the files are opened with the app")
            .await;
        self.imp().toast_overlay.dismiss_all();
    }

    /// Files opened with the app from Files, or dropped: only they are
    /// shown. A folder under the destination of the imports is renamed, any
    /// other one is imported from (D63).
    async fn rename_opened(&self, folder: &Path) {
        let page = self.rename_page().imp();
        let files = [folder.join("P1021394.JPG"), folder.join("IMG_2041.MOV")];
        self.window.open_paths(&files);
        let only = until(WAIT, || self.shown_rename_rows().len() == 2).await;
        let old: Vec<String> = self
            .shown_rename_rows()
            .iter()
            .map(|r| r.old.clone())
            .collect();
        self.check(only, &format!("two files opened are the rows: {old:?}"));
        self.opened_are_renamed(folder).await;
        let skipped = page.skipped_label.get_visible();
        self.window.open_paths(&[folder.join("P1021394.RW2")]);
        self.check(
            skipped && !page.skipped_label.get_visible(),
            "the files skipped are not told of while other files are looked at",
        );
        self.expect(
            "a RAW file opened alone is shown as its photo",
            || {
                (self.shown_rename_rows().into_iter())
                    .map(|r| r.old)
                    .collect()
            },
            |rows: &Vec<String>| *rows == ["P1021394.JPG"],
        )
        .await;
        // The folder of the tour is the destination for a while.
        let settings = self.window.settings().clone();
        let destination = settings.string("destination-folder");
        let above = folder
            .parent()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        let set = settings.set_string("destination-folder", &above);
        self.window.open_paths(&[folder.to_owned()]);
        let all = until(WAIT, || self.shown_rename_rows().len() == KITS).await;
        self.check(
            set.is_ok()
                && all
                && self.imp().view_stack.visible_child_name().as_deref() == Some("rename"),
            "a folder opened under the destination has all its files on the Rename view",
        );
        let back = settings.set_string("destination-folder", &destination);
        self.check(back.is_ok(), "the setting is put back");
        self.background_over("a folder elsewhere is opened").await;
        // The folder added at the start is not under it: it is imported from.
        if let Some(name) = self.folder.clone()
            && let Some(source) = std::env::var_os("HARVEST_DEBUG_FOLDERS")
        {
            let source = PathBuf::from(
                source
                    .to_string_lossy()
                    .split(':')
                    .next()
                    .unwrap_or_default(),
            );
            let shown = self.window.shown_source_path();
            self.window.open_paths(&[source]);
            let imported = until(WAIT, || {
                self.imp().view_stack.visible_child_name().as_deref() == Some("import")
                    && self.title() == name
            })
            .await;
            self.check(
                imported,
                &format!(
                    "a folder opened elsewhere is imported from: {}",
                    self.title()
                ),
            );
            self.background_over("the source shown before comes back")
                .await;
            // The source shown before, again.
            if let Some(shown) = shown {
                self.window.open_card(&shown);
                until(WAIT, || {
                    self.window.shown_source_path().as_ref() == Some(&shown)
                })
                .await;
                self.background_over("the Rename view comes back").await;
            }
            self.imp().view_stack.set_visible_child_name("rename");
            self.expect(
                "the Rename view is shown",
                || self.rename_page().is_mapped(),
                |m| *m,
            )
            .await;
        }
    }

    /// The two files opened stay the rows once they have new names, also in
    /// folders of the pattern, and once those are undone.
    async fn opened_are_renamed(&self, folder: &Path) {
        let page = self.rename_page().imp();
        let before = sums(folder);
        let rows = || -> Vec<String> {
            (self.shown_rename_rows().into_iter())
                .map(|row| row.old)
                .collect()
        };
        let opened = rows();
        for organize in [false, true] {
            if organize {
                self.rename_page()
                    .set_pattern_text("{YYYY}/{name}{ext|lower}");
                page.folders_row.set_active(true);
            }
            let ready = until(WAIT, || {
                let in_folder = |new: &String| new.contains('/') == organize;
                page.rename_button.is_sensitive()
                    && (self.shown_rename_rows().iter())
                        .all(|row| row.new.as_ref().is_some_and(in_folder))
            })
            .await;
            self.imp().toast_overlay.dismiss_all();
            self.rename_page().activate_action("rename.run", None).ok();
            let renamed = self.renamed().await;
            until(WAIT, || rows().len() == 2).await;
            let after = rows();
            self.check(
                ready
                    && renamed
                    && after.len() == 2
                    && after.iter().all(|row| !opened.contains(row))
                    && after.iter().all(|row| row.contains('/') == organize),
                &format!("the files opened are shown with their new names: {after:?}"),
            );
            self.imp().toast_overlay.dismiss_all();
            WidgetExt::activate_action(&self.window, "win.undo-rename", None).ok();
            let back = until(WAIT, || sums(folder) == before).await;
            until(WAIT, || rows() == opened).await;
            let undone = rows();
            self.check(
                back && undone == opened,
                &format!("the files opened are shown after an undo: {undone:?}"),
            );
        }
        page.folders_row.set_active(false);
        page.preset_row.set_selected(Preset::DateTime.index());
        until(WAIT, || {
            (self.shown_rename_rows().iter())
                .all(|row| row.new.as_ref().is_some_and(|new| !new.contains('/')))
        })
        .await;
    }

    /// “Open in Files” on the details of a rename whose folder is gone: a
    /// toast says so.
    async fn open_gone_folder(&self, folder: &Path) {
        let aside = folder.with_extension("aside");
        let moved = fs::rename(folder, &aside).is_ok();
        self.imp().toast_overlay.dismiss_all();
        WidgetExt::activate_action(&self.window, "win.open-renamed", None).ok();
        let told = super::super::journal::folder_gone_text(folder);
        let said = until(WAIT, || self.toast_texts().contains(&told)).await;
        let texts = self.toast_texts();
        let back = fs::rename(&aside, folder).is_ok();
        self.check(
            moved && said && back,
            &format!("Open in Files on a rename whose folder is gone says so: {texts:?}"),
        );
        self.imp().toast_overlay.dismiss_all();
    }

    /// The rename in the Log: its row opens its details, whose “Undo Rename”
    /// undoes it; then it is told as undone.
    async fn rename_in_log(&self, folder: &Path, before: &BTreeMap<String, (String, SystemTime)>) {
        let imp = self.imp();
        let page = self.rename_page();
        self.imp().toast_overlay.dismiss_all();
        until(WAIT, || page.imp().rename_button.is_sensitive()).await;
        page.activate_action("rename.run", None).ok();
        self.renamed().await;
        self.imp().toast_overlay.dismiss_all();
        imp.view_stack.set_visible_child_name("log");
        // Read anew: before, the rows of the renames undone are at the top.
        self.log_read().await;
        let listed = until(WAIT, || {
            let (rows, _) = self.window.journal_rows();
            rows.first()
                .is_some_and(|row| row.contains("tour-renaming"))
        })
        .await;
        self.check(listed, "the rename is the first row of the Log");
        self.import_under_a_rename_is_shown().await;
        self.log_page_takes_focus(0, "rename", "the details of a rename")
            .await;
        self.log_read().await;
        let _ = imp
            .journal_list
            .activate_action("list.activate-item", Some(&0u32.to_variant()));
        self.expect(
            "a row opens the details of the rename with its 6 files, the comment too",
            || {
                (
                    imp.journal_view.visible_page_tag(),
                    imp.renamed_list.observe_children().n_items(),
                    imp.journal_back.is_visible() && imp.renamed_undo.is_visible(),
                    imp.renamed_list.is_mapped(),
                )
            },
            |(tag, files, buttons, shown)| {
                tag.as_deref() == Some("rename") && *files == 6 && *buttons && *shown
            },
        )
        .await;
        self.survey("the details of a rename", || {
            self.current_targets(&[Target::RenamedUndo])
        })
        .await;
        self.open_gone_folder(folder).await;
        self.import_over_a_rename_leads_back().await;
        self.log_read().await;
        let _ = imp
            .journal_list
            .activate_action("list.activate-item", Some(&0u32.to_variant()));
        let again = until(WAIT, || imp.renamed_undo.is_mapped()).await;
        self.check(again, "the row opens the details of the rename again");
        imp.renamed_undo.activate();
        let back = until(WAIT, || sums(folder) == *before).await;
        self.check(back, "Undo Rename of its details undoes it");
        let undone = until(WAIT, || !imp.renamed_undo.is_visible()).await;
        self.check(undone, "the details tell it as undone, without Undo Rename");
        self.background_over("the Log goes back to its list").await;
        self.imp().toast_overlay.dismiss_all();
        self.window.journal_back();
        until(WAIT, || {
            imp.journal_view.visible_page_tag().as_deref() == Some("imports")
        })
        .await;
        imp.view_stack.set_visible_child_name("rename");
        self.expect(
            "the Rename view is shown",
            || self.rename_page().is_mapped(),
            |m| *m,
        )
        .await;
    }

    /// A notification shows an import while the details of a rename are
    /// open: “Back” leads to the list then, not to those details, which have
    /// neither their title nor “Back” any more.
    async fn import_over_a_rename_leads_back(&self) {
        let imp = self.imp();
        let import = self.window.with_database(|db| db.latest_import());
        let (Some(Ok(Some(import))), Some(app)) = (import, self.window.application()) else {
            return;
        };
        app.activate_action("show-import", Some(&import.to_variant()));
        let tag = || imp.journal_view.visible_page_tag();
        let shown = until(WAIT, || tag().as_deref() == Some("details")).await;
        self.background_over("going back from an import").await;
        self.window.journal_back();
        let back = until(WAIT, || tag().as_deref() != Some("details")).await;
        self.check(
            shown && back && tag().as_deref() == Some("imports"),
            &format!(
                "from an import shown over a rename \"Back\" leads to the list: {:?}",
                tag()
            ),
        );
        if tag().as_deref() != Some("imports") {
            imp.journal_view.pop_to_tag("imports");
        }
        self.background_over("the list of the Log").await;
    }

    /// A file changed after a rename keeps its new name when that is undone
    /// (D86): the toast leads to the details, which list that file alone and
    /// say why; the other files have their old names.
    async fn rename_undone_in_part(
        &self,
        folder: &Path,
        before: &BTreeMap<String, (String, SystemTime)>,
    ) {
        let imp = self.imp();
        let page = self.rename_page();
        imp.toast_overlay.dismiss_all();
        until(WAIT, || page.imp().rename_button.is_sensitive()).await;
        page.activate_action("rename.run", None).ok();
        self.renamed().await;
        imp.toast_overlay.dismiss_all();
        let files = self.window.with_database(|db| {
            let last = db.last_rename()?.unwrap_or_default();
            db.files_of_rename(last)
        });
        let files = files.and_then(Result::ok).unwrap_or_default();
        // One that goes with no other.
        let alone = files
            .iter()
            .find(|file| files.iter().filter(|f| f.kit == file.kit).count() == 1);
        let Some(file) = alone else {
            self.check(false, "a file of the rename that goes with no other");
            return;
        };
        let set_time = |path: &str, time: SystemTime| {
            fs::File::options()
                .write(true)
                .open(path)
                .and_then(|f| f.set_modified(time))
        };
        let time = fs::metadata(&file.new_path).and_then(|m| m.modified());
        let Ok(time) = time else {
            self.check(false, "the time of a renamed file");
            return;
        };
        let later = time + Duration::from_secs(60);
        self.check(
            set_time(&file.new_path, later).is_ok(),
            "a renamed file is changed",
        );
        self.background_over("the undo of a rename").await;
        WidgetExt::activate_action(&self.window, "win.undo-rename", None).ok();
        let show = || {
            find_all::<gtk::Button>(imp.toast_overlay.upcast_ref())
                .into_iter()
                .find(|b| b.action_name().as_deref() == Some("win.show-rename"))
        };
        self.expect(
            "a toast says that 4 of 5 files have their old names, with a button",
            || (self.toast_texts(), show().is_some()),
            |(texts, button)| *button && (texts.iter()).any(|t| t.contains('4') && t.contains('5')),
        )
        .await;
        if let Some(button) = show() {
            button.activate();
        }
        let names = (
            crate::db::file_name(&file.new_path).to_owned(),
            crate::db::file_name(&file.old_path).to_owned(),
        );
        self.expect(
            "it shows the details of the rename: the file left alone, and why",
            || {
                let rows: Vec<(String, String)> =
                    find_all::<adw::ActionRow>(imp.renamed_list.upcast_ref())
                        .iter()
                        .map(|row| {
                            let old = row.subtitle().unwrap_or_default();
                            (row.title().to_string(), old.to_string())
                        })
                        .collect();
                let left = &imp.renamed_left;
                let why = left.is_mapped().then(|| left.label().to_string());
                (imp.journal_view.visible_page_tag(), rows, why)
            },
            |(tag, rows, why)| {
                tag.as_deref() == Some("rename")
                    && *rows == [names.clone()]
                    && why.as_ref().is_some_and(|why| why.starts_with("1 "))
            },
        )
        .await;
        self.survey("the details of a rename undone in part", || {
            self.current_targets(&[])
        })
        .await;
        imp.toast_overlay.dismiss_all();
        self.window.journal_back();
        // As it was, for the steps to come.
        let put_back = fs::rename(&file.new_path, &file.old_path)
            .and_then(|()| set_time(&file.old_path, time));
        self.check(
            put_back.is_ok() && sums(folder) == *before,
            "the others have their old names",
        );
        imp.view_stack.set_visible_child_name("rename");
        self.rename_page().look_again();
        self.background_over("the folder is read again").await;
    }

    /// A notification of an import listed under a newer rename shows that
    /// import, not the row at its place among the imports alone.
    async fn import_under_a_rename_is_shown(&self) {
        let imp = self.imp();
        let import = self.window.with_database(|db| db.latest_import());
        let (Some(Ok(Some(import))), Some(app)) = (import, self.window.application()) else {
            return;
        };
        app.activate_action("show-import", Some(&import.to_variant()));
        let shown = until(WAIT, || {
            imp.journal_view.visible_page_tag().as_deref() == Some("details")
                && imp.journal_shown.borrow().as_ref().map(|i| i.id) == Some(import)
        })
        .await;
        self.check(
            shown,
            &format!(
                "a notification of the import under the rename shows that import: {:?}",
                imp.journal_shown.borrow().as_ref().map(|i| i.id)
            ),
        );
        self.window.journal_back();
        until(WAIT, || {
            imp.journal_view.visible_page_tag().as_deref() == Some("imports")
        })
        .await;
    }

    /// A rename that was broken off, as the program finds it at a start: a
    /// file has the name in between. The start takes it back and says so.
    async fn rename_broken_off(
        &self,
        folder: &Path,
        before: &BTreeMap<String, (String, SystemTime)>,
    ) {
        let Ok(mut database) = Database::open(&crate::db::default_path()) else {
            self.check(false, "the database can be opened");
            return;
        };
        let root = folder.canonicalize().unwrap_or_else(|_| folder.to_owned());
        let old = root.join("P1021395.JPG");
        let Ok(meta) = fs::metadata(&old) else {
            self.check(false, "the photo is there");
            return;
        };
        use std::os::unix::fs::MetadataExt;
        let file = FileOfRename {
            position: 0,
            kit: 0,
            old_path: old.to_string_lossy().into_owned(),
            temp_path: String::new(),
            new_path: root.join("new.JPG").to_string_lossy().into_owned(),
            size: meta.len(),
            // The time of a file the tour wrote, which has one.
            mtime_ns: crate::on_disk::mtime_ns(&meta).unwrap_or_default(),
            inode: meta.ino(),
            state: RenamedState::Planned,
        };
        let new = NewRename {
            started_at: 1,
            root: &root.to_string_lossy(),
            pattern: "{name}",
            two_phases: true,
            numbers: None,
        };
        let Ok(PlannedRename::Written(id)) = database.plan_rename(&new, &[file]) else {
            self.check(false, "a rename is written down");
            return;
        };
        let moved = fs::rename(&old, root.join(format!(".harvest-{id}-0"))).is_ok();
        self.check(
            moved && sums(folder) != *before,
            "the photo has the hidden name in between",
        );
        self.imp().toast_overlay.dismiss_all();
        // Closed meanwhile, the window waits for it; the tour goes on.
        let closed = Rc::new(Cell::new(false));
        let handler = self.window.connect_close_request({
            let closed = closed.clone();
            move |window| {
                if window.files_are_renamed() {
                    return glib::Propagation::Proceed;
                }
                closed.set(true);
                glib::Propagation::Stop
            }
        });
        self.window.recover_renames();
        self.window.close();
        let waited = !closed.get() && self.window.is_visible();
        let closes = until(WAIT, || closed.get()).await;
        self.window.disconnect(handler);
        self.window.imp().close_after_rename.set(false);
        self.check(
            waited && closes,
            "closed while a rename is taken back at the start, the window waits for it, then closes",
        );
        let back = until(WAIT, || sums(folder) == *before).await;
        self.check(back, "a start takes back the rename that was broken off");
        let told = until(WAIT, || !self.toast_texts().is_empty()).await;
        self.check(
            told && self
                .toast_texts()
                .iter()
                .any(|t| t.contains("tour-renaming")),
            &format!("a toast says so: {:?}", self.toast_texts()),
        );
        self.background_over("the tour goes on").await;
        self.imp().toast_overlay.dismiss_all();
    }
}

/// The contents of the files of `sums`, whatever their names.
fn contents(sums: &BTreeMap<String, (String, SystemTime)>) -> Vec<(String, SystemTime)> {
    let mut all: Vec<(String, SystemTime)> = sums.values().cloned().collect();
    all.sort();
    all
}

/// The folder of the tour to rename in, made anew in its cache: the files
/// and a comment of gThumb; and whether it was made.
fn rename_folder() -> (PathBuf, bool) {
    let folder = glib::user_cache_dir().join("harvest").join("tour-renaming");
    let _ = fs::remove_dir_all(&folder);
    let made = fs::create_dir_all(&folder).is_ok()
        && FILES.iter().all(|(name, after)| {
            let time = SystemTime::UNIX_EPOCH + Duration::from_secs(TAKEN + after);
            let bytes = format!("{name} of the tour");
            write_at(&folder.join(name), bytes.as_bytes(), time).is_ok()
        });
    let comments = folder.join(".comments");
    let made = made
        && fs::create_dir_all(&comments).is_ok()
        && fs::write(comments.join(COMMENT.0), COMMENT.1).is_ok();
    (folder, made)
}

/// The comment of gThumb of the first photo is in `.comments` of `folder`,
/// under the name of the file there with the contents the photo had in
/// `before` and `.xml`.
fn comment_with_photo(folder: &Path, before: &BTreeMap<String, (String, SystemTime)>) -> bool {
    let Some((photo, _)) = before.get("P1021394.JPG") else {
        return false;
    };
    let comment = crate::copy::hex(&Sha1::digest(COMMENT.1));
    let comments = sums(&folder.join(".comments"));
    sums(folder)
        .into_iter()
        .find(|(_, (sum, _))| sum == photo)
        .is_some_and(|(name, _)| {
            comments
                .get(&format!("{name}.xml"))
                .is_some_and(|(sum, _)| *sum == comment)
        })
}
