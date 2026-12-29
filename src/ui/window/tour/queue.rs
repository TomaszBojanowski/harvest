// SPDX-License-Identifier: GPL-3.0-or-later

//! The cards that wait for their turn in the tour (D77), with two cards and
//! the import by itself on. The second card comes during an import from the
//! first, or while files of the first are deleted: it says what it waits
//! for and is imported by itself after the end, at once when nothing went
//! wrong, also behind the Log, and otherwise once the summary is closed.
//! Taken away meanwhile, or with the import by itself turned off, it is not
//! imported.

use std::path::Path;

use super::deleting::Kept;
use super::*;
use crate::sources::Source;
use crate::volumes;

/// What the banner of a card that waits says, in English and in Polish.
pub(super) const FOR_THE_IMPORT: [&str; 2] = [
    "Waiting for the current import to finish",
    "Czeka na koniec trwającego importu",
];
const FOR_THE_DELETION: [&str; 2] = [
    "Waiting for the current deletion to finish",
    "Czeka na koniec trwającego usuwania",
];
pub(super) const FOR_THE_SUMMARY: [&str; 2] = [
    "Waiting for the import summary to be closed",
    "Czeka na zamknięcie podsumowania importu",
];

/// The toast of an import that made way for the card that waited.
fn finished(card: &str) -> [String; 2] {
    [
        format!("Import from {card} finished"),
        format!("Zakończono import z\u{a0}karty {card}"),
    ]
}

/// `banner` is one of `texts`.
pub(super) fn says(banner: Option<&String>, texts: [&str; 2]) -> bool {
    banner.is_some_and(|banner| texts.contains(&banner.as_str()))
}

/// How many files the folder of the test card at `root` has.
fn files_on(root: &Path) -> usize {
    std::fs::read_dir(root.join("DCIM/100TEST")).map_or(0, Iterator::count)
}

impl Tour {
    /// The card comes with a new shot, unless its photos are away, as the
    /// monitor of the volumes tells it.
    fn comes(&self, card: &Source) {
        if card.path.join("DCIM").is_dir() {
            self.another_photo(card);
        }
        self.window
            .volume_event(volumes::Event::Added(card.clone()));
    }

    fn goes(&self, card: &Source) {
        if let Some(mount) = card.mount().cloned() {
            self.window.volume_event(volumes::Event::Removed(mount));
        }
    }

    /// Chooses `card` with its row in the sidebar, which a narrow window
    /// shows first.
    pub(super) async fn choose(&self, card: &Source) {
        let imp = self.imp();
        if imp.split_view.is_collapsed() {
            imp.split_view.set_show_sidebar(true);
        }
        let row = || {
            find_all::<gtk::ListBoxRow>(imp.sidebar.upcast_ref())
                .into_iter()
                .find(|row| texts(row.upcast_ref()).first() == Some(&card.name))
        };
        let found = until(WAIT, || row().is_some()).await;
        if let Some(row) = row() {
            row.activate();
        }
        let shown = until(WAIT, || self.shows(card)).await;
        self.check(
            found && shown,
            &format!("{} is chosen in the sidebar", card.name),
        );
    }

    /// `card` is the source of the Import view.
    fn shows(&self, card: &Source) -> bool {
        self.window.shown_source_path().as_deref() == Some(card.path.as_path())
    }

    /// Chooses `card`, which shows its shots; its banner.
    pub(super) async fn banner_of(&self, card: &Source) -> Option<String> {
        self.choose(card).await;
        until(WAIT, || self.page() == "files").await;
        self.banner()
    }

    /// An import from `card` is under way.
    pub(super) fn imports_from(&self, card: &Source) -> bool {
        let source = self.window.job_source();
        self.window.import_is_running() && source.is_some_and(|(path, _)| path == card.path)
    }

    /// Imports all the shots of the card shown, held at its first read.
    async fn held_import(&self) {
        self.activate("win.select-all");
        hold();
        self.start_import("date").await;
    }

    fn view(&self) -> Option<String> {
        let view = self.imp().view_stack.visible_child_name();
        view.map(|name| name.to_string())
    }

    /// The first card, in before the start too, offers its new shots during
    /// an import from the second: clicked, its button puts it in the queue,
    /// and it says that it waits for the end of the import; after an import
    /// without problems it is imported at once (D77).
    pub(super) async fn offered_during_an_import(&self, first: &Source, second: &Source) {
        let settings = self.window.settings().clone();
        let on = settings.set_boolean("auto-import", true);
        self.choose(second).await;
        until(WAIT, || self.page() == "files").await;
        let imports = self.imports();
        self.held_import().await;
        let name = &first.name;
        let texts = [
            format!("New photos on {name}"),
            format!("Nowe zdjęcia na karcie {name}"),
        ];
        let offered = self.banner_of(first).await;
        self.click_banner();
        let waits = until(WAIT, || says(self.banner().as_ref(), FOR_THE_IMPORT)).await;
        self.check(
            on.is_ok()
                && offered.as_ref().is_some_and(|banner| texts.contains(banner))
                && waits
                && self.imports_from(second)
                && self.imports() == imports + 1,
            &format!(
                "clicked during an import, the banner of a card in before the start says that it waits: {offered:?} then {:?}",
                self.banner()
            ),
        );
        let next = let_until(|| self.imports_from(first)).await;
        self.check(
            next,
            "after the import without problems that card is imported by itself",
        );
        go_on();
        self.leave_summary().await;
        let states = self.import_states();
        self.check(
            states.len() == imports + 2
                && states.iter().all(|s| *s == ImportState::Finished)
                && self.banner().is_none(),
            &format!("both imports came to their end, and the card says no more: {states:?}"),
        );
        let off = settings.set_boolean("auto-import", false);
        self.check(off.is_ok(), "the setting is off again");
    }

    /// Both cards are in, the first shown with its shots, and nothing runs.
    pub(super) async fn cards_wait(&self, first: &Source, second: &Source) {
        let settings = self.window.settings().clone();
        let on = settings.set_boolean("auto-import", true);
        self.check(on.is_ok(), "new shots are to be imported by themselves");
        self.goes_on_at_once(first, second).await;
        self.goes_on_behind_the_log(first, second).await;
        self.unreadable_in_its_turn(first, second).await;
        self.taken_away_meanwhile(first, second).await;
        self.waits_for_the_deletion(first, second).await;
        self.turned_off_meanwhile(first, second).await;
        self.named_with_marks(first, second).await;
        self.ejects_before_the_next(first, second).await;
        self.waits_for_the_summary(first, second).await;
        let off = settings.set_boolean("auto-import", false);
        self.goes(second);
        self.expect(
            "the first card is shown with its shots again, the second away",
            || (self.shows(first), self.page()),
            |(shown, page)| *shown && page == "files",
        )
        .await;
        self.check(off.is_ok(), "the setting is put back");
    }

    /// Inserted during an import, the second card says that it waits for
    /// its end, and is imported by itself once the import has ended without
    /// problems.
    async fn goes_on_at_once(&self, first: &Source, second: &Source) {
        let imports = self.imports();
        self.held_import().await;
        self.comes(second);
        let banner = self.banner_of(second).await;
        self.check(
            says(banner.as_ref(), FOR_THE_IMPORT)
                && self.window.refusal_of(&second.path).is_none()
                && self.imports_from(first)
                && self.imports() == imports + 1,
            &format!("a card inserted during an import waits for its end, and says so: {banner:?}"),
        );
        let import = self.window.with_database(|db| db.latest_import());
        // Held again once the import of the second runs.
        let next = let_until(|| self.imports_from(second)).await;
        // Its screen comes with the start of the import, held at its first read.
        let shown = until(WAIT, || self.shows(second) && self.page() == "progress").await;
        self.check(
            next && shown,
            &format!(
                "after an import without problems the card that waited is imported by itself: {}",
                self.page()
            ),
        );
        if let Some(Ok(Some(import))) = import {
            self.shows_the_import_that_made_way(&first.name, import)
                .await;
        } else {
            self.check(false, "the import of the first card is in the Log");
        }
        go_on();
        self.leave_summary().await;
        let states = self.import_states();
        self.check(
            states.len() == imports + 2
                && states.iter().all(|s| *s == ImportState::Finished)
                && self.banner().is_none(),
            &format!("both imports came to their end, and the card says no more: {states:?}"),
        );
    }

    /// The toast of the import from `card`, whose summary made way, names the
    /// card; its button shows that import in the Log, with its gate.
    async fn shows_the_import_that_made_way(&self, card: &str, import: i64) {
        let imp = self.imp();
        let texts = finished(card);
        let told = until(WAIT, || {
            self.toast_texts().iter().any(|t| texts.contains(t))
        })
        .await;
        self.check(
            told,
            &format!(
                "a toast says that the import from {card} finished: {:?}",
                self.toast_texts()
            ),
        );
        self.survey("the import of the card that waited, with the toast", || {
            self.current_targets(&[Target::ToastShow, Target::ToastDismiss])
        })
        .await;
        let button = find_all::<gtk::Button>(imp.toast_overlay.upcast_ref())
            .into_iter()
            .find(|b| b.action_name().as_deref() == Some("app.show-import"));
        if let Some(button) = button {
            button.emit_clicked();
        }
        self.expect(
            "its button shows the details of that import in the Log, with its gate",
            || {
                (
                    self.view(),
                    imp.journal_view.visible_page_tag().map(|t| t.to_string()),
                    imp.journal_shown.borrow().as_ref().map(|i| i.id),
                    imp.journal_summary.gate_card().is_mapped(),
                )
            },
            |(view, page, shown, gate)| {
                view.as_deref() == Some("log")
                    && page.as_deref() == Some("details")
                    && *shown == Some(import)
                    && *gate
            },
        )
        .await;
        self.window.journal_back();
        self.window.show_view("import");
        imp.toast_overlay.dismiss_all();
    }

    /// The window is at the Log when the import of the first card ends: the
    /// second is read and imported behind it, and the Log stays, with the
    /// keyboard focus where it was.
    async fn goes_on_behind_the_log(&self, first: &Source, second: &Source) {
        let imp = self.imp();
        self.goes(second);
        until(WAIT, || self.shows(first) && self.page() == "files").await;
        let imports = self.imports();
        self.held_import().await;
        self.comes(second);
        self.window.show_view("log");
        let at_log = until(WAIT, || imp.journal_list.is_mapped()).await;
        let next = let_until(|| self.imports_from(second)).await;
        let progress = imp.progress_page.upcast_ref::<gtk::Widget>();
        let focus_away = RootExt::focus(&self.window).is_some_and(|f| f.is_ancestor(progress));
        self.check(
            at_log && next && self.shows(second) && self.view().as_deref() == Some("log"),
            &format!(
                "a card that waited is read and imported behind the Log, which stays: {:?}",
                self.view()
            ),
        );
        self.check(
            !focus_away,
            "the keyboard focus is not taken to the import behind the Log",
        );
        go_on();
        let over = until(WAIT, || {
            self.imports() == imports + 2 && !self.window.import_is_running()
        })
        .await;
        self.check(
            over && self.view().as_deref() == Some("log"),
            "the Log stays until the end of that import too",
        );
        self.window.show_view("import");
        self.leave_summary().await;
    }

    /// The second card cannot be read when its turn comes, as a card that
    /// fails: its folder of photos is away. Its page says so, nothing is
    /// imported, and it waits no more: read once it can be, it is not
    /// imported by itself.
    async fn unreadable_in_its_turn(&self, first: &Source, second: &Source) {
        self.goes(second);
        until(WAIT, || self.shows(first) && self.page() == "files").await;
        let imports = self.imports();
        let photos = second.path.join("DCIM");
        let aside = second.path.join("DCIM.aside");
        let away = std::fs::rename(&photos, &aside).is_ok();
        self.held_import().await;
        self.comes(second);
        go_on();
        let told = until(WAIT, || {
            self.shows(second) && self.page() == "failed" && !self.window.import_is_running()
        })
        .await;
        pause(300).await;
        let title = self.imp().failed_page.title();
        self.check(
            away && told
                && self.imports() == imports + 1
                && ["Cannot Read Card", "Nie można odczytać karty"].contains(&title.as_str()),
            &format!(
                "a card that cannot be read in its turn says so, and nothing is imported from it: {} {title}",
                self.page()
            ),
        );
        let back = std::fs::rename(&aside, &photos).is_ok();
        self.window.card_changed(&second.path);
        let read = until(WAIT, || self.shows(second) && self.page() == "files").await;
        pause(500).await;
        self.check(
            back && read
                && self.imports() == imports + 1
                && !self.window.import_is_running()
                && self.banner().is_none(),
            &format!(
                "read once it can be, it waits no more and is not imported by itself: {:?}",
                self.banner()
            ),
        );
    }

    /// Taken away while it waits, the second card is not imported: the
    /// import of the first ends with its summary.
    async fn taken_away_meanwhile(&self, first: &Source, second: &Source) {
        self.goes(second);
        until(WAIT, || self.shows(first) && self.page() == "files").await;
        let imports = self.imports();
        self.held_import().await;
        self.comes(second);
        self.goes(second);
        go_on();
        let summary = until(WAIT, || self.page() == "summary").await;
        pause(300).await;
        self.check(
            summary
                && self.shows(first)
                && self.page() == "summary"
                && !self.window.import_is_running()
                && self.imports() == imports + 1,
            "a card taken away while it waits is not imported: the import ends with its summary",
        );
    }

    /// The summary of the first card is open, with its gate. The second
    /// comes while its files are deleted and says that it waits for that;
    /// after "Cancel" for the summary to be closed. Once the rest is deleted
    /// it is imported by itself, at once.
    async fn waits_for_the_deletion(&self, first: &Source, second: &Source) {
        let root = first.path.as_path();
        let (delete, _) = self.imp().summary_page.gate_card().buttons();
        let kept = Kept::of(root);
        let imports = self.imports();
        let open = until(WAIT, || delete.is_mapped() && delete.is_sensitive()).await;
        // Held before its first file.
        hold();
        let answered = self.delete("delete").await;
        let deleting = until(WAIT, || self.window.deletion_is_running()).await;
        self.check(
            open && answered && deleting,
            "the files of the first card are being deleted",
        );
        self.comes(second);
        self.expect(
            "a card inserted during a deletion waits in the sidebar, the window stays at the summary",
            || (self.shows(first), self.page()),
            |(shown, page)| *shown && page == "summary",
        )
        .await;
        let banner = self.banner_of(second).await;
        self.check(
            says(banner.as_ref(), FOR_THE_DELETION) && self.window.deletion_is_running(),
            &format!("and says that it waits for the end of the deletion: {banner:?}"),
        );
        let files = files_on(root);
        let one = let_until(|| files_on(root) < files).await;
        self.activate("win.stop-deleting");
        go_on();
        let stopped = until(WAIT, || !self.window.deletion_is_running()).await;
        self.expect(
            "after \"Cancel\" the card waits for the summary to be closed",
            || self.banner(),
            |banner| says(banner.as_ref(), FOR_THE_SUMMARY),
        )
        .await;
        pause(300).await;
        let left = files_on(root);
        self.check(
            one && stopped
                && left > 0
                && self.imports() == imports
                && !self.window.import_is_running(),
            &format!("and is not imported: {left} of {files} files are left"),
        );
        // The rest, from the summary.
        self.choose(first).await;
        let again = until(WAIT, || delete.is_mapped() && delete.is_sensitive()).await;
        let answered = self.delete("delete").await;
        self.expect(
            "once all that was left is deleted the card is imported by itself, at once",
            || (self.imports(), self.shows(second), files_on(root)),
            |(n, shown, left)| *n == imports + 1 && *shown && *left == 0,
        )
        .await;
        self.check(again && answered, "the rest was asked for");
        self.leave_summary().await;
        kept.put_back();
        self.window.card_changed(root);
        self.imp().toast_overlay.dismiss_all();
    }

    /// With the import by itself turned off while it waits, the second card
    /// waits no more, and is not imported after the end.
    async fn turned_off_meanwhile(&self, first: &Source, second: &Source) {
        let settings = self.window.settings().clone();
        self.goes(second);
        self.expect(
            "the first card is read again with its files back",
            || {
                let shots = self.window.shown_list().map(|list| list.shots().len());
                (self.shows(first), self.page(), shots)
            },
            |(shown, page, shots)| *shown && page == "files" && *shots == Some(SHOTS),
        )
        .await;
        let imports = self.imports();
        self.held_import().await;
        self.comes(second);
        let waits = self.banner_of(second).await;
        let off = settings.set_boolean("auto-import", false);
        self.expect(
            "with the import by itself turned off the card waits no more",
            || self.banner(),
            Option::is_none,
        )
        .await;
        let on = settings.set_boolean("auto-import", true);
        go_on();
        let over = until(WAIT, || !self.window.import_is_running()).await;
        pause(300).await;
        self.check(
            says(waits.as_ref(), FOR_THE_IMPORT)
                && off.is_ok()
                && on.is_ok()
                && over
                && self.window.summary_import().is_some()
                && self.imports() == imports + 1
                && self.banner().is_none(),
            "and is not imported after the end, also with the setting on again",
        );
        self.choose(first).await;
        self.leave_summary().await;
    }

    /// The import from the second card, named with the marks of markup,
    /// makes way for the first: the toast names it as it is.
    async fn named_with_marks(&self, first: &Source, second: &Source) {
        self.choose(second).await;
        until(WAIT, || self.page() == "files").await;
        self.goes(first);
        self.held_import().await;
        let import = self.window.with_database(|db| db.latest_import());
        self.comes(first);
        let next = let_until(|| self.imports_from(first)).await;
        self.check(
            next && second.name.contains('&'),
            &format!("{} makes way for {}", second.name, first.name),
        );
        if let Some(Ok(Some(import))) = import {
            self.shows_the_import_that_made_way(&second.name, import)
                .await;
        }
        go_on();
        self.leave_summary().await;
    }

    /// With "Eject the Card Automatically" on, and a gate that does not
    /// hold the card back (the files wait for an upload), the first card is
    /// tried to be ejected before the second has its turn; the second is
    /// imported all the same.
    async fn ejects_before_the_next(&self, first: &Source, second: &Source) {
        let settings = self.window.settings().clone();
        let set = settings.set_boolean("eject-after-import", true).is_ok()
            && settings.set_boolean("delete-after-upload", true).is_ok();
        self.goes(second);
        until(WAIT, || self.shows(first) && self.page() == "files").await;
        let imports = self.imports();
        self.imp().toast_overlay.dismiss_all();
        self.held_import().await;
        self.comes(second);
        let waits = self.banner_of(second).await;
        self.choose(first).await;
        let next = let_until(|| self.imports_from(second)).await;
        let texts = [
            format!("Card {} can be removed", first.name),
            format!("Card {} Cannot Be Ejected", first.name),
            format!("Kartę {} można wyjąć", first.name),
            format!("Karty {} nie można wysunąć", first.name),
        ];
        let tried = until(WAIT, || {
            (self.toast_texts().iter()).any(|t| texts.iter().any(|text| t.starts_with(text)))
        })
        .await;
        self.check(
            set && says(waits.as_ref(), FOR_THE_IMPORT) && tried,
            &format!(
                "the first card is tried to be ejected before the next has its turn: {:?}",
                self.toast_texts()
            ),
        );
        self.check(
            next && self.imports() == imports + 2,
            "and the card that waited is imported all the same",
        );
        go_on();
        until(WAIT, || !self.window.import_is_running()).await;
        let off = settings.set_boolean("eject-after-import", false).is_ok()
            && settings.set_boolean("delete-after-upload", false).is_ok();
        self.check(off, "the settings are put back");
        self.imp().toast_overlay.dismiss_all();
        self.leave_summary().await;
        self.choose(first).await;
    }

    /// An import of the first card with an error ends with its summary:
    /// the second waits for it to be closed, and is imported by itself then.
    async fn waits_for_the_summary(&self, first: &Source, second: &Source) {
        self.goes(second);
        until(WAIT, || self.shows(first) && self.page() == "files").await;
        let imports = self.imports();
        slow::FAILING.store(1, Ordering::Relaxed);
        self.held_import().await;
        self.comes(second);
        go_on();
        let summary = until(WAIT, || {
            self.page() == "summary" && !self.window.import_is_running()
        })
        .await;
        slow::FAILING.store(0, Ordering::Relaxed);
        pause(300).await;
        let failed = self.import_states().first() == Some(&ImportState::Interrupted);
        self.check(
            summary && failed && self.shows(first) && self.page() == "summary",
            "an import with an error ends with its summary while a card waits",
        );
        let banner = self.banner_of(second).await;
        self.check(
            says(banner.as_ref(), FOR_THE_SUMMARY)
                && self.imports() == imports + 1
                && !self.window.import_is_running(),
            &format!("the card waits for the summary to be closed, and says so: {banner:?}"),
        );
        self.activate("win.close-summary");
        self.expect(
            "once the summary is closed the card is imported by itself",
            || (self.imports(), self.shows(second)),
            |(n, shown)| *n == imports + 2 && *shown,
        )
        .await;
        self.leave_summary().await;
    }
}
