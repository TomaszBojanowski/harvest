// SPDX-License-Identifier: GPL-3.0-or-later

//! The deletion of the files of an import from the test card in the tour
//! (D56, D57), which is on ramfs: the gate closed and open, the question,
//! a deletion cancelled in the middle, what a program that ended in the
//! middle left, the rest with a file that changed on the card, and what the
//! Log says of it.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use super::*;
use crate::sources::Source;
use crate::volumes;

impl Tour {
    /// The buttons of the gate on `summary`: the one that deletes and
    /// “Cancel”.
    fn gate_buttons(summary: &ImportSummary) -> (gtk::Button, gtk::Button) {
        summary.gate_card().buttons()
    }

    /// The files of the latest import, on the card at `root`.
    pub(super) fn on_card(&self, root: &Path) -> Vec<PathBuf> {
        self.window
            .with_database(|db| {
                let id = db.latest_import().ok().flatten()?;
                db.files(id).ok()
            })
            .flatten()
            .unwrap_or_default()
            .iter()
            .map(|file| root.join(&file.source_path))
            .collect()
    }

    /// Those of them still there.
    fn left(&self, root: &Path) -> Vec<PathBuf> {
        let mut files = self.on_card(root);
        files.retain(|path| path.exists());
        files
    }

    fn question(&self) -> Option<adw::AlertDialog> {
        self.window.visible_dialog().and_downcast()
    }

    /// Clicks the button that deletes, and its answer.
    async fn delete(&self, answer: &str) -> bool {
        let (delete, _) = Self::gate_buttons(&self.imp().summary_page);
        delete.activate();
        if !until(2_000, || self.question().is_some()).await {
            self.check(false, "the files are asked for before they are deleted");
            return false;
        }
        pause(SETTLE).await;
        let Some(dialog) = self.question() else {
            return false;
        };
        let label = dialog.response_label(answer);
        let button = find_all::<gtk::Button>(dialog.upcast_ref())
            .into_iter()
            .find(|b| b.label().as_deref() == Some(label.as_str()));
        if let Some(button) = &button {
            button.activate();
        }
        until(2_000, || self.question().is_none()).await && button.is_some()
    }

    /// What the toast on screen says, with its buttons.
    pub(super) fn toast_texts(&self) -> Vec<String> {
        let overlay = self.imp().toast_overlay.upcast_ref::<gtk::Widget>();
        let mut found = Vec::new();
        let mut child = overlay.first_child();
        while let Some(widget) = child {
            child = widget.next_sibling();
            if widget.type_().name() == "AdwToastWidget" {
                found.extend(texts(&widget));
            }
        }
        found
    }

    pub(super) async fn deleting(&self) {
        let (Some(card), Some(folder)) = (self.card.clone(), self.folder.clone()) else {
            return;
        };
        let Some(row) = self.in_sidebar(&Target::Source(card.clone())).await else {
            return;
        };
        row.activate();
        until(10_000, || self.title() == card && self.page() == "files").await;
        let Some(root) = self.window.shown_source_path() else {
            self.check(false, "the card is shown");
            return;
        };
        let kept = Kept::of(&root);
        let other = root.join("DCIM/100TEST/NOTES.TXT");
        self.check(
            std::fs::write(&other, b"not of the import").is_ok(),
            "there is a file on the card that is not of the import",
        );
        self.card_that_stays(&root).await;
        // The card goes by itself, but not while its files can be deleted.
        let set = self
            .window
            .settings()
            .set_boolean("eject-after-import", true);
        self.check(set.is_ok(), "the card is to be ejected after an import");
        self.gate_closed().await;
        pause(1_000).await;
        self.check(
            !self.window.is_ejecting(&root) && self.toast_texts().is_empty(),
            "a card whose files can be deleted does not go by itself",
        );
        self.asks_to_delete(&root).await;
        self.cancelled_deletion(&root).await;
        self.broken_off(&root).await;
        self.deleted_but_one(&root, &other).await;
        kept.put_back();
        self.window.card_changed(&root);
        let again = until(10_000, || {
            self.page() == "files"
                && self
                    .window
                    .shown_list()
                    .is_some_and(|l| l.shots().len() == SHOTS)
        })
        .await;
        self.check(again, "the card is read again once its files are back");
        self.done_ejects(&root).await;
        if let Some(row) = self.in_sidebar(&Target::Source(folder.clone())).await {
            row.activate();
            until(10_000, || self.title() == folder && self.page() == "files").await;
        }
    }

    /// A card that cannot be ejected, as no one may unmount in the tour,
    /// stays, with why, and is as it was: with “Eject” of the window and
    /// with the button in the sidebar.
    async fn card_that_stays(&self, root: &Path) {
        for in_sidebar in [false, true] {
            if in_sidebar {
                let Some(button) = self.in_sidebar(&Target::EjectInSidebar).await else {
                    return;
                };
                button.activate();
            } else {
                self.activate("win.eject");
            }
            let refused = until(10_000, || self.question().is_some()).await;
            let heading = self.question().and_then(|d| d.heading());
            self.check(
                refused && heading.as_ref().is_some_and(|h| h.contains("LUMIX")),
                &format!("a card that cannot be ejected says why: {heading:?}"),
            );
            if let Some(dialog) = self.question() {
                dialog.close();
                until(2_000, || self.question().is_none()).await;
            }
            let back = until(5_000, || {
                self.page() == "files"
                    && !self.window.is_ejecting(root)
                    && self
                        .window
                        .shown_list()
                        .is_some_and(|l| l.shots().len() == SHOTS)
            })
            .await;
            self.check(back, "a card that stays is shown as it was");
            if self.imp().split_view.is_collapsed() {
                self.imp().split_view.set_show_sidebar(false);
                pause(SETTLE).await;
            }
        }
    }

    /// “Done” ejects the card that stayed as its files could be deleted, when
    /// that is set and nothing went wrong (D58); no one may in the tour.
    async fn done_ejects(&self, root: &Path) {
        let (delete, _) = Self::gate_buttons(&self.imp().summary_page);
        let empty = root.join("DCIM/100TEST/P1000009.JPG");
        for (set, wrong) in [(false, false), (true, true), (true, false)] {
            let made = if wrong {
                let made = std::fs::write(&empty, b"");
                self.window.card_changed(root);
                made
            } else {
                Ok(())
            };
            let shots = SHOTS + usize::from(wrong);
            until(10_000, || self.shows_shots(shots)).await;
            let settings = self.window.settings();
            let asked = settings.set_boolean("eject-after-import", set);
            self.imp().toast_overlay.dismiss_all();
            pause(2 * SETTLE).await;
            self.activate("win.select-all");
            self.start_import("date").await;
            let gate = until(10_000, || {
                self.page() == "summary" && delete.is_mapped() && delete.is_sensitive() != wrong
            })
            .await;
            pause(500).await;
            if !set {
                self.gate_beside_or_below().await;
            }
            let before = self.toast_texts();
            self.imp().summary_page.done_button().activate();
            until(2_000, || self.page() == "files").await;
            let told = if set && !wrong {
                until(10_000, || !self.toast_texts().is_empty()).await
            } else {
                pause(1_500).await;
                self.toast_texts().is_empty()
            };
            self.check(
                made.is_ok() && asked.is_ok() && gate && before.is_empty() && told,
                &format!(
                    "\"Done\" and the card: to be ejected {set}, something wrong {wrong}: {:?}",
                    self.toast_texts()
                ),
            );
            if wrong {
                let gone = std::fs::remove_file(&empty);
                self.window.card_changed(root);
                let back = until(10_000, || self.shows_shots(SHOTS)).await;
                self.check(gone.is_ok() && back, "the empty file is gone");
            }
        }
        let back = self
            .window
            .settings()
            .set_boolean("eject-after-import", false);
        self.check(back.is_ok(), "the setting is put back");
        self.imp().toast_overlay.dismiss_all();
        pause(2 * SETTLE).await;
    }

    fn shows_shots(&self, shots: usize) -> bool {
        let shown = self.window.shown_list();
        self.page() == "files" && shown.is_some_and(|l| l.shots().len() == shots)
    }

    /// An import with an error has its gate closed, with the reason, and
    /// open once it is finished.
    async fn gate_closed(&self) {
        let summary = &self.imp().summary_page;
        let (delete, _) = Self::gate_buttons(summary);
        self.activate("win.select-all");
        slow::FAILING.store(1, Ordering::Relaxed);
        self.start_import("counter").await;
        until(10_000, || self.page() == "summary").await;
        let closed = until(5_000, || delete.is_mapped()).await;
        let texts = summary.gate_card().texts();
        self.check(
            closed
                && !delete.is_sensitive()
                && delete
                    .tooltip_text()
                    .is_some_and(|t| texts.contains(&t.to_string())),
            &format!("an import with an error has its gate closed: {texts:?}"),
        );
        self.survey("the summary with the gate closed", &self.import_targets());
        slow::FAILING.store(0, Ordering::Relaxed);
        summary.resume_button().activate();
        let open = until(10_000, || delete.is_mapped() && delete.is_sensitive()).await;
        pause(SETTLE).await;
        let texts = summary.gate_card().texts();
        self.check(
            open && texts.len() == 3 && texts[1].contains('5'),
            &format!("finished, it has its gate open in one row: {texts:?}"),
        );
        self.check(
            summary.gate_card().delete_text().contains('5'),
            "the button says how many files",
        );
        self.survey("the summary with the gate open", &self.import_targets());
    }

    /// With the sidebar of a window of 1200 px the gate is under the buttons,
    /// without it next to them; the buttons are in one line in both, and the
    /// time it took is not a line of its own. In a narrow window it is under
    /// them.
    async fn gate_beside_or_below(&self) {
        let imp = self.imp();
        let summary = imp.summary_page.imp();
        let place = |widget: &gtk::Widget| widget.compute_bounds(&self.window);
        let buttons = [
            &*summary.done_button,
            &*summary.eject_button,
            &*summary.open_button,
        ];
        let narrow = imp.split_view.is_collapsed();
        for sidebar in [true, false] {
            if narrow && sidebar {
                continue;
            }
            if !narrow {
                imp.split_view.set_show_sidebar(sidebar);
                pause(3 * SETTLE).await;
            }
            let at: Vec<_> = buttons
                .iter()
                .filter_map(|b| place(b.upcast_ref()))
                .collect();
            let gate = place(summary.gate_card.upcast_ref());
            let (Some(gate), [first, second, third]) = (gate, &at[..]) else {
                self.check(false, "the buttons and the gate are on screen");
                return;
            };
            let line = first.y() == second.y() && second.y() == third.y();
            let below = gate.y() >= third.y() + third.height();
            let beside = gate.x() >= third.x() + third.width() && gate.y() < first.y();
            let parts = find_all::<gtk::Label>(summary.details.upcast_ref());
            let last = parts.last().map(|l| l.label()).unwrap_or_default();
            self.check(
                (line || narrow)
                    && if narrow || sidebar { below } else { beside }
                    && last.contains(" · "),
                &format!(
                    "the gate with the sidebar {sidebar}, narrow {narrow}: below {below}, \
                     beside {beside}, the buttons in a line {line}, {last}"
                ),
            );
        }
        if !narrow {
            imp.split_view.set_show_sidebar(true);
            pause(3 * SETTLE).await;
        }
    }

    /// The question before a deletion: “Cancel” is the default, and leaves
    /// everything as it is.
    async fn asks_to_delete(&self, root: &Path) {
        let (delete, _) = Self::gate_buttons(&self.imp().summary_page);
        // Not uploaded, they wait for that when it is asked for.
        let settings = self.window.settings().clone();
        for (asked, can) in [(true, false), (false, true)] {
            let set = settings.set_boolean("delete-after-upload", asked);
            let follows = until(5_000, || delete.is_sensitive() == can).await;
            let texts = self.imp().summary_page.gate_card().texts();
            self.check(
                set.is_ok() && follows && texts.iter().any(|t| t.contains('5')),
                &format!("deleting only after the upload, {asked}: {texts:?}"),
            );
        }
        delete.activate();
        until(2_000, || self.question().is_some()).await;
        pause(SETTLE).await;
        let Some(dialog) = self.question() else {
            self.check(false, "the files are asked for before they are deleted");
            return;
        };
        let destructive = adw::ResponseAppearance::Destructive;
        self.check(
            dialog.default_response().as_deref() == Some("cancel")
                && dialog.close_response() == "cancel"
                && dialog.response_appearance("delete") == destructive
                && dialog.heading().is_some_and(|h| h.contains('5'))
                && dialog.body().contains("Pictures"),
            &format!(
                "the question has “Cancel” as its default: {}",
                dialog.body()
            ),
        );
        let cancel = dialog.response_label("cancel");
        let focused = RootExt::focus(&self.window)
            .and_downcast::<gtk::Button>()
            .and_then(|b| b.label());
        self.check(
            focused.as_deref() == Some(cancel.as_str()),
            &format!("“Cancel” has the keyboard focus: {focused:?}"),
        );
        dialog.close();
        until(2_000, || self.question().is_none()).await;
        pause(SETTLE).await;
        self.check(
            !self.window.deletion_is_running() && self.left(root).len() == 5,
            "Escape deletes nothing",
        );
        let answered = self.delete("cancel").await;
        self.check(
            answered && !self.window.deletion_is_running() && self.left(root).len() == 5,
            "“Cancel” deletes nothing",
        );
    }

    /// A deletion says how far it got; “Cancel” ends it with the file under
    /// way, and the rest can be deleted.
    async fn cancelled_deletion(&self, root: &Path) {
        let summary = &self.imp().summary_page;
        let (delete, cancel) = Self::gate_buttons(summary);
        slow::DELAY_MS.store(500, Ordering::Relaxed);
        let answered = self.delete("delete").await;
        let running = until(2_000, || {
            self.window.deletion_is_running() && cancel.is_mapped() && !delete.is_mapped()
        })
        .await;
        self.check(answered && running, "the files are being deleted");
        pause(SETTLE).await;
        self.check(
            RootExt::focus(&self.window).is_some_and(|f| f == cancel),
            "\"Cancel\" has the keyboard focus while files are deleted",
        );
        self.check(
            !summary.done_button().is_sensitive(),
            "\"Done\" waits for the end of the deletion",
        );
        self.survey(
            "the summary while files are deleted",
            &self.import_targets(),
        );
        let one = until(5_000, || {
            summary
                .gate_card()
                .texts()
                .first()
                .is_some_and(|t| t.contains("1"))
        })
        .await;
        self.check(
            one && self.left(root).len() < 5,
            &format!(
                "a deletion counts its files: {:?}",
                summary.gate_card().texts()
            ),
        );
        cancel.activate();
        let stopped = until(5_000, || !self.window.deletion_is_running()).await;
        slow::DELAY_MS.store(0, Ordering::Relaxed);
        let left = self.left(root).len();
        let offered = until(5_000, || delete.is_mapped() && delete.is_sensitive()).await;
        let texts = summary.gate_card().texts();
        self.check(
            stopped && left > 1 && left < 5,
            &format!("\"Cancel\" leaves {left} files on the card"),
        );
        self.check(
            offered
                && texts.len() == 5
                && summary
                    .gate_card()
                    .delete_text()
                    .contains(&left.to_string()),
            &format!("the rest can be deleted: {texts:?}"),
        );
        self.check(
            summary.done_button().is_sensitive(),
            "\"Done\" is back after the deletion",
        );
    }

    /// What a program that ended in the middle of a deletion left is written
    /// down once its card is there, and nothing is deleted for it.
    async fn broken_off(&self, root: &Path) {
        let left = self.left(root);
        let Some(gone) = left.first() else {
            return;
        };
        let import = self.window.with_database(|db| {
            let import = db.latest_import().ok().flatten()?;
            db.deletion_starts(import, 1).ok()?;
            Some(import)
        });
        let removed = std::fs::remove_file(gone).is_ok();
        let source: Option<Source> = (self.imp().sources.borrow().iter())
            .find(|e| e.source.path == root)
            .map(|e| e.source.clone());
        let (Some(Some(import)), Some(source)) = (import, source) else {
            self.check(false, "there is a deletion to break off");
            return;
        };
        self.window.volume_event(volumes::Event::Added(source));
        let deleted =
            |path: &Path| {
                let files = self.window.with_database(|db| db.files(import).ok());
                files.flatten().unwrap_or_default().iter().any(|f| {
                    root.join(&f.source_path) == path && f.state == FileState::DeletedFromCard
                })
            };
        let settled = until(5_000, || {
            let open = self.window.with_database(|db| db.deletions_broken_off());
            deleted(gone) && matches!(open, Some(Ok(open)) if open.is_empty())
        })
        .await;
        self.check(
            removed && settled && self.left(root).len() == left.len() - 1,
            "what a deletion broken off took is written down, and no more",
        );
        // So it is at the start, once the cards there are known.
        let begun = self
            .window
            .with_database(|db| db.deletion_starts(import, 1));
        self.window.volume_event(volumes::Event::Ready);
        let settled = until(5_000, || {
            let open = self.window.with_database(|db| db.deletions_broken_off());
            matches!(open, Some(Ok(open)) if open.is_empty())
        })
        .await;
        self.check(
            matches!(begun, Some(Ok(()))) && settled,
            "a deletion broken off is settled at the start",
        );
        pause(SETTLE).await;
    }

    /// The rest is deleted but a file that changed on the card; the copies
    /// and what is not of the import stay, and the Log says it.
    async fn deleted_but_one(&self, root: &Path, other: &Path) {
        let imp = self.imp();
        let summary = &imp.summary_page;
        let (delete, cancel) = Self::gate_buttons(summary);
        let left = self.left(root);
        let Some(changed) = left.last() else {
            self.check(false, "there is a file to change");
            return;
        };
        let file = std::fs::File::options().write(true).open(changed);
        let moved = file.and_then(|f| f.set_modified(SystemTime::now() - Duration::from_secs(61)));
        self.window.show_gates();
        let told = until(5_000, || summary.gate_card().texts().len() == 6).await;
        self.check(
            moved.is_ok() && told,
            &format!(
                "a file that changed on the card is told: {:?}",
                summary.gate_card().texts()
            ),
        );
        let label = summary.gate_card().delete_text();
        self.check(
            label.contains(&(left.len() - 1).to_string()),
            &format!("and is not one of those to delete: {label}"),
        );
        self.check(
            !self.window.is_ejecting(root) && self.toast_texts().is_empty(),
            "the card does not go by itself after part of a deletion",
        );
        let answered = self.delete("delete").await;
        let over = until(10_000, || {
            !self.window.deletion_is_running() && !delete.is_mapped() && !cancel.is_mapped()
        })
        .await;
        self.check(
            answered && over && self.left(root) == [changed.clone()],
            &format!("the rest is deleted: {:?}", self.left(root)),
        );
        let texts = summary.gate_card().texts();
        self.check(
            texts.len() == 3 && texts[0].contains('4') && texts[1].contains('1'),
            &format!("the summary says what was deleted and what stays: {texts:?}"),
        );
        // The toast says it too, for a while.
        let toast = self.toast_texts();
        self.check(
            toast.iter().any(|t| t.contains("LUMIX")),
            &format!("a toast says what was deleted: {toast:?}"),
        );
        // Then the card is ejected by itself, which no one may in the tour.
        let close = find_all::<gtk::Button>(self.imp().toast_overlay.upcast_ref())
            .into_iter()
            .find(|b| {
                std::iter::successors(b.parent(), gtk::Widget::parent)
                    .any(|w| w.type_().name() == "AdwToastWidget")
            });
        if let Some(close) = close {
            close.emit_clicked();
        }
        let told = until(10_000, || {
            let now = self.toast_texts();
            !now.is_empty() && now != toast && !self.window.is_ejecting(root)
        })
        .await;
        self.check(
            told,
            &format!("the card goes by itself after it: {:?}", self.toast_texts()),
        );
        let back = self
            .window
            .settings()
            .set_boolean("eject-after-import", false);
        self.check(back.is_ok(), "the setting is put back");
        self.imp().toast_overlay.dismiss_all();
        pause(2 * SETTLE).await;
        self.survey("the summary after a deletion", &self.import_targets());
        self.check(
            other.exists(),
            "what is not of the import stays on the card",
        );
        let copies = self.window.destination();
        let whole = self.window.with_database(|db| {
            let id = db.latest_import().ok().flatten()?;
            let files = db.files(id).ok()?;
            Some(files.iter().all(|f| copies.join(&f.target_path).exists()))
        });
        self.check(whole == Some(Some(true)), "every copy stays");
        let done = summary.done_button();
        self.check(
            RootExt::focus(&self.window).is_some_and(|f| f == done || f.is_ancestor(&done)),
            "the keyboard focus goes on to \"Done\"",
        );
        done.activate();
        let read = until(10_000, || {
            self.page() == "files"
                && self
                    .window
                    .shown_list()
                    .is_some_and(|l| l.shots().len() == 1)
        })
        .await;
        self.check(read, "the card is read again after the deletion");
        // It is to be ejected with “Done” too.
        pause(1_500).await;
        self.imp().toast_overlay.dismiss_all();
        pause(2 * SETTLE).await;

        self.open_latest().await;
        let said = until(5_000, || imp.journal_summary.deleted_texts().len() == 2).await;
        let texts = imp.journal_summary.deleted_texts();
        self.check(
            said && texts[1].contains('1') && !imp.journal_summary.gate_card().is_visible(),
            &format!("the Log says when the files were deleted: {texts:?}"),
        );
        self.survey("the details of a deleted import", &self.current_targets());
        self.back_to_the_list().await;
        self.window.show_view("import");
        pause(SETTLE).await;
    }
}

impl Tour {
    /// Deletions under load: in each round the card, an image, is imported
    /// and uploaded, and while that goes and `HARVEST_TOUR_FOLDERS` is looked
    /// through, its files are deleted, stopped and gone on with at random
    /// moments, with the upload paused and its server changed. In the end
    /// the card has none of them and all that is not of the import, every
    /// copy is as the file was, and the server has each. The files are put
    /// back from `HARVEST_TOUR_ORIGINALS`.
    pub(super) async fn stress_delete(&self) {
        let mapped = until(10_000, || self.window.is_mapped()).await;
        let shown = until(60_000, || self.page() == "files").await;
        self.check(mapped && shown, "the card is shown");
        let (Some(server), Some(root), Some(folder), Some(originals)) = (
            var("HARVEST_TOUR_IMMICH"),
            self.window.shown_source_path(),
            var("HARVEST_TOUR_FOLDERS").map(PathBuf::from),
            var("HARVEST_TOUR_ORIGINALS").map(PathBuf::from),
        ) else {
            self.check(false, "the server, the card and the folders are there");
            self.finish();
            return;
        };
        let set = self.window.settings().set_boolean("immich-auto", true);
        let other = root.join("DCIM/NOTES.TXT");
        let written = std::fs::write(&other, b"not of the import");
        self.check(
            set.is_ok() && written.is_ok(),
            "there is a file on the card that is not of the import",
        );
        let base = self.window.destination();
        let mut random = Random::new();
        for n in 0..STRESS_PASSES {
            let account = format!("{server}/delete-{}-{n}", std::process::id());
            self.set_server(&account, "good-key").await;
            let destination = base.join(format!("round-{n}"));
            let import = self.stress_import_to(&destination).await;
            let summary = until(60_000, || self.page() == "summary").await;
            self.check(summary, &format!("import {n} is done"));
            let longer = media_under(&folder).into_keys();
            let longer = longer.filter(|file| make_longer(file).is_ok()).count();
            let told = self.window.look_through_again(vec![folder.clone()]);
            let stops = self.delete_and_stop(&mut random, &account).await;
            let left = self.left(&root);
            let states = self.window.with_database(|db| {
                let files = db.files(import).ok()?;
                let deleted = files.iter().all(|f| f.state == FileState::DeletedFromCard);
                Some((files.len(), deleted, db.deletions_broken_off().ok()?))
            });
            self.check(
                longer > 100 && stops.is_some() && left.is_empty(),
                &format!("deletion {n}: {stops:?} stops, {} files left", left.len()),
            );
            self.check(
                matches!(states.flatten(), Some((files, true, open)) if files > 100 && open.is_empty()),
                &format!("every file of round {n} is written down as deleted"),
            );
            self.check(
                std::fs::read(&other).is_ok_and(|b| b == b"not of the import"),
                "what is not of the import stays",
            );
            self.check(
                self.all_copies_right(&originals, &destination),
                &format!("every copy of round {n} is as the file was"),
            );
            self.imp().uploading.pretended.set(None);
            self.set_server(&account, "good-key").await;
            self.window.upload_now(import);
            let done = until(120_000, || self.upload_is_whole(import)).await;
            let on_server = self.all_on_server(&account, &[import]).await;
            self.check(
                done && on_server,
                &format!("the server has every copy: {}", self.upload_left(&[import])),
            );
            let _ = told.recv().await;
            self.activate("win.close-summary");
            let back = put_back(&originals, &root);
            self.window.card_changed(&root);
            let read = until(30_000, || {
                let shown = self.window.shown_list();
                self.page() == "files" && shown.is_some_and(|l| l.shots().len() > 100)
            })
            .await;
            self.check(
                back.is_ok() && read,
                &format!("round {n}: the card is as it was: {back:?}"),
            );
            eprintln!("harvest: tour: stress: {} deletions done", n + 1);
        }
        pause(SETTLE).await;
        self.finish();
    }

    /// Deletes the files of the import of the summary, stopped and gone on
    /// with at random moments until all are gone; how often, unless it does
    /// not come to an end.
    async fn delete_and_stop(&self, random: &mut Random, account: &str) -> Option<u32> {
        let (delete, cancel) = Self::gate_buttons(&self.imp().summary_page);
        let uploading = &self.imp().uploading;
        // Some seconds for all of them.
        slow::DELAY_MS.store(15, Ordering::Relaxed);
        for stops in 0..STRESS_STOPS {
            if !until(30_000, || delete.is_mapped() && delete.is_sensitive()).await {
                return None;
            }
            match random.below(4) {
                0 => uploading
                    .pretended
                    .set(Some(crate::ui::upload_group::Wait::Power)),
                1 => self.set_server("http://127.0.0.1:1", "good-key").await,
                2 => self.set_server(account, "good-key").await,
                _ => uploading.pretended.set(None),
            }
            self.window.upload_again();
            if !self.delete("delete").await {
                return None;
            }
            pause(random.below(900)).await;
            if random.below(6) > 0 {
                cancel.activate();
            }
            if !until(60_000, || !self.window.deletion_is_running()).await {
                return None;
            }
            let over = until(30_000, || {
                !cancel.is_mapped() && (!delete.is_mapped() || delete.is_sensitive())
            })
            .await;
            if over && !delete.is_mapped() {
                slow::DELAY_MS.store(0, Ordering::Relaxed);
                self.imp().toast_overlay.dismiss_all();
                return u32::try_from(stops).ok();
            }
        }
        None
    }
}

/// Copies the files under `from` to `to`, with their times.
fn put_back(from: &Path, to: &Path) -> std::io::Result<()> {
    for entry in std::fs::read_dir(from)? {
        let path = entry?.path();
        let Some(name) = path.file_name() else {
            continue;
        };
        let target = to.join(name);
        if path.is_dir() {
            std::fs::create_dir_all(&target)?;
            put_back(&path, &target)?;
        } else {
            std::fs::write(&target, std::fs::read(&path)?)?;
            let time = std::fs::metadata(&path)?.modified()?;
            let file = std::fs::File::options().write(true).open(&target)?;
            file.set_modified(time)?;
        }
    }
    Ok(())
}

/// What can be clicked of the gate on `summary` now.
pub(super) fn gate_targets(summary: &ImportSummary) -> Vec<Target> {
    let (delete, cancel) = Tour::gate_buttons(summary);
    [
        (delete.is_mapped(), Target::DeleteFromCard),
        (cancel.is_mapped(), Target::StopDeleting),
    ]
    .into_iter()
    .filter(|(shown, _)| *shown)
    .map(|(_, target)| target)
    .collect()
}

/// The files of the card as they were, with their times.
struct Kept(Vec<(PathBuf, Vec<u8>, SystemTime)>);

impl Kept {
    fn of(root: &Path) -> Self {
        let folder = root.join("DCIM/100TEST");
        let entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
        Self(
            entries
                .filter_map(|entry| {
                    let path = entry.path();
                    let time = entry.metadata().ok()?.modified().ok()?;
                    Some((path.clone(), std::fs::read(path).ok()?, time))
                })
                .collect(),
        )
    }

    fn put_back(&self) {
        for (path, bytes, time) in &self.0 {
            let written = std::fs::write(path, bytes)
                .and_then(|()| std::fs::File::options().write(true).open(path))
                .and_then(|file| file.set_modified(*time));
            if let Err(e) = written {
                eprintln!("harvest: tour: cannot put back {}: {e}", path.display());
            }
        }
    }
}
