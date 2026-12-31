// SPDX-License-Identifier: GPL-3.0-or-later

//! A card inserted in the tour (D59): shown when the system starts the app
//! for it, its new shots imported by themselves when that is set, and the
//! reasons why they are not; and an import that ends while another window is
//! the active one. The card is taken away and put back as the monitor of the
//! volumes tells it.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicU8;

use super::*;
use crate::sources::Source;
use crate::volumes;

/// What `banner` says once it is shown: the text a person reads, without
/// the markup of its title.
pub(super) fn shown_banner(banner: &adw::Banner) -> Option<String> {
    let shown = banner.is_mapped() && banner.is_revealed();
    let label = find_all::<gtk::Label>(banner.upcast_ref()).into_iter();
    shown
        .then(|| label.map(|label| label.text().to_string()).next())
        .flatten()
}

impl Tour {
    fn card_source(&self) -> Option<Source> {
        (self.imp().sources.borrow().iter())
            .find(|e| e.source.is_card())
            .map(|e| e.source.clone())
    }

    /// Takes the card away and puts it back.
    pub(super) async fn insert_again(&self, card: &Source) {
        if let Some(mount) = card.mount().cloned() {
            self.window.volume_event(volumes::Event::Removed(mount));
        }
        pause(SETTLE).await;
        self.window
            .volume_event(volumes::Event::Added(card.clone()));
    }

    /// Makes the photo of `card` without a date a new shot: of contents that
    /// no import has seen, as one of known contents is imported already
    /// (D105). The card read before is read again once it is shown.
    pub(super) fn another_photo(&self, card: &Source) {
        static MADE: AtomicU8 = AtomicU8::new(0);
        let path = card.path.join("DCIM/100TEST/P1000004.JPG");
        let changed = std::fs::metadata(&path)
            .and_then(|meta| meta.modified())
            .and_then(|time| {
                let mut bytes = std::fs::read(&path)?;
                bytes.push(MADE.fetch_add(1, Ordering::Relaxed));
                write_at(&path, &bytes, time)
            });
        self.check(changed.is_ok(), &format!("{} has a new shot", card.name));
    }

    /// What the banner over the shots says, as it reads.
    pub(super) fn banner(&self) -> Option<String> {
        shown_banner(&self.imp().auto_banner)
    }

    pub(super) fn imports(&self) -> usize {
        self.import_states().len()
    }

    /// Both cards were in before the start: with the import by itself on,
    /// the second, named with the marks of markup, offers its new shots in
    /// a banner, and nothing is imported until its button is clicked.
    async fn offered_at_start(&self, card: &Source) {
        let settings = self.window.settings().clone();
        let imports = self.imports();
        let without = self.banner_of(card).await;
        let on = settings.set_boolean("auto-import", true);
        // As it reads, with the marks of its name.
        let name = &card.name;
        let texts = [
            format!("New photos on {name}"),
            format!("Nowe zdjęcia na karcie {name}"),
        ];
        let told = until(WAIT, || {
            self.banner().is_some_and(|banner| texts.contains(&banner))
        })
        .await;
        pause(500).await;
        self.check(
            without.is_none() && on.is_ok() && told && self.imports() == imports,
            &format!(
                "a card in before the start offers its new shots, without an import: {:?} then {:?}",
                without,
                self.banner()
            ),
        );
        self.survey("the shots of a card in before the start", || {
            self.import_targets(&[Target::BannerImport])
        })
        .await;
        self.click_banner();
        self.expect(
            "its button imports the new shots, and the banner goes",
            || (self.imports(), self.banner()),
            |(n, banner)| *n == imports + 1 && banner.is_none(),
        )
        .await;
        until(WAIT, || self.page() == "summary").await;
        self.leave_summary().await;
        let off = settings.set_boolean("auto-import", false);
        self.check(off.is_ok(), "the setting is off again");
    }

    /// Clicks the button of the banner over the shots.
    pub(super) fn click_banner(&self) {
        let banner = &self.imp().auto_banner;
        let button = find_all::<gtk::Button>(banner.upcast_ref())
            .into_iter()
            .find(|b| b.is_mapped());
        if let Some(button) = button {
            button.emit_clicked();
        }
    }

    /// The card is put back, and nothing is imported, with a reason that is
    /// not `before`; the reason.
    pub(super) async fn refused(&self, card: &Source, what: &str, before: &str) -> String {
        let imports = self.imports();
        self.insert_again(card).await;
        let told = until(WAIT, || {
            self.page() == "files" && self.banner().is_some_and(|b| b != before)
        })
        .await;
        let banner = self.banner().unwrap_or_default();
        self.check(
            told && self.imports() == imports,
            &format!("{what}, nothing is imported by itself: {banner}"),
        );
        banner
    }

    /// The import panel warns of the empty file too, with its name as it is,
    /// and that the card may be damaged.
    async fn warned_of_the_empty_file(&self) {
        self.activate("win.import");
        let panel = self.window.import_panel();
        let warning = || shown_banner(&panel.imp().warning_banner);
        until(WAIT, || warning().is_some()).await;
        let told = warning().unwrap_or_default();
        self.check(
            told.contains("R&D.JPG")
                && ["damaged", "uszkodzonej"]
                    .iter()
                    .any(|word| told.contains(word)),
            &format!("the import panel names the empty file as it is: {told:?}"),
        );
        self.window.close_import();
        until(WAIT, || !self.window.import_is_open()).await;
    }

    /// Two cards: with the import by itself on, the second waits for its
    /// turn (D77, `queue.rs`). Without it (D74) the second, inserted during
    /// an import from the first, waits in the sidebar while the window stays
    /// at the import; taken away, it leaves the import going, and the first
    /// taken away stops it.
    pub(super) async fn two_cards(&self) {
        self.window_shown().await;
        let second_name = var("HARVEST_TOUR_SECOND_CARD").unwrap_or_default();
        let cards = || -> Vec<Source> {
            (self.imp().sources.borrow().iter())
                .filter(|e| e.source.is_card())
                .map(|e| e.source.clone())
                .collect()
        };
        self.expect("both cards are found", || cards().len(), |n| *n == 2)
            .await;
        let found = cards();
        let first = (found.iter())
            .find(|c| Some(&c.name) == self.card.as_ref())
            .cloned();
        let second = found.iter().find(|c| c.name == second_name).cloned();
        let (Some(first), Some(second)) = (first, second) else {
            self.check(false, &format!("the two cards: {found:?}"));
            self.finish();
            return;
        };
        self.another_photo(&first);
        self.window.card_changed(&first.path);
        self.offered_at_start(&second).await;
        self.offered_during_an_import(&first, &second).await;
        // The second is away until the import runs.
        if let Some(mount) = second.mount().cloned() {
            self.window.volume_event(volumes::Event::Removed(mount));
        }
        self.expect(
            "the first card is shown with its shots, the second away",
            || (self.window.shown_source_path(), self.page(), cards().len()),
            |(shown, page, n)| {
                shown.as_deref() == Some(first.path.as_path()) && page == "files" && *n == 1
            },
        )
        .await;
        self.no_access(&first).await;
        self.cards_wait(&first, &second).await;
        self.activate("win.select-all");
        hold();
        self.start_import("date").await;
        let progress = self.imp().progress_page.get();
        let copied = let_until(|| progress.verified() >= 1).await;
        self.check(
            copied,
            "a file of the first card is copied, and the import waits",
        );
        self.window
            .volume_event(volumes::Event::Added(second.clone()));
        self.expect(
            "a card inserted during an import waits in the sidebar, the window stays at the import",
            || {
                (
                    cards().len(),
                    self.page(),
                    self.window.shown_source_path(),
                    self.window.import_is_running(),
                )
            },
            |(n, page, shown, running)| {
                *n == 2
                    && page == "progress"
                    && shown.as_deref() == Some(first.path.as_path())
                    && *running
            },
        )
        .await;
        if let Some(mount) = second.mount().cloned() {
            self.window.volume_event(volumes::Event::Removed(mount));
        }
        let more = let_until(|| progress.verified() >= 2).await;
        self.check(
            more && self.window.import_is_running() && self.page() == "progress",
            "the second card taken away leaves the import going",
        );
        // The first taken away: its next read fails, and the card is gone.
        slow::FAILING.store(1, Ordering::Relaxed);
        if let Some(mount) = first.mount().cloned() {
            self.window.volume_event(volumes::Event::Removed(mount));
        }
        go_on();
        self.expect(
            "the first card taken away stops its import",
            || {
                (
                    self.page(),
                    self.window.import_is_running(),
                    self.window.summary_import(),
                )
            },
            |(page, running, import)| page == "summary" && !running && import.is_some(),
        )
        .await;
        slow::FAILING.store(0, Ordering::Relaxed);
        let stopped = self.window.summary_import().and_then(|import| {
            let state = self.window.with_database(|db| db.import_state(import));
            state.and_then(Result::ok).flatten()
        });
        self.check(
            stopped == Some(ImportState::Interrupted),
            &format!("the import of the first card waits to be finished: {stopped:?}"),
        );
        self.finish();
    }

    pub(super) async fn inserting(&self) {
        let (Some(card), Some(folder)) = (self.card_source(), self.folder.clone()) else {
            return;
        };
        let root = card.path.clone();
        let settings = self.window.settings().clone();
        self.opened_for(&root).await;

        // Without the setting it is only shown.
        let imports = self.imports();
        self.insert_again(&card).await;
        let shown = until(WAIT, || self.title() == card.name && self.page() == "files").await;
        pause(500).await;
        self.check(
            shown && self.imports() == imports && self.banner().is_none(),
            "a card that is inserted is shown, and nothing is imported",
        );

        self.thumbnail_made_again(&card).await;

        let set = settings.set_boolean("auto-import", true);
        self.check(set.is_ok(), "new shots are to be imported by themselves");
        self.another_photo(&card);
        self.imported_by_itself(&card).await;
        self.another_photo(&card);
        let pattern = settings.string("path-pattern");
        let session = settings.set_string("path-pattern", "{session}/{name}{ext}");
        self.check(session.is_ok(), "the pattern needs a name of the session");
        let one = self
            .refused(&card, "without a name of the session", "")
            .await;
        let back = settings.set_string("path-pattern", &pattern);
        self.check(back.is_ok(), "the pattern is put back");
        let empty = root.join("DCIM/100TEST/R&D.JPG");
        let made = std::fs::write(&empty, b"");
        self.check(made.is_ok(), "there is an empty file on the card");
        self.refused(&card, "with an empty file", &one).await;
        self.warned_of_the_empty_file().await;
        let gone = std::fs::remove_file(&empty);
        self.check(gone.is_ok(), "the empty file is gone");
        self.busy(&card, &folder).await;
        let off = settings.set_boolean("auto-import", false);
        self.check(off.is_ok(), "the setting is put back");
        self.unseen().await;
    }

    /// A photo that could not be read when its card was pulled out has its
    /// thumbnail once the card is back.
    async fn thumbnail_made_again(&self, card: &Source) {
        use std::os::unix::fs::PermissionsExt;
        let path = card.path.join("DCIM/100TEST/P1000004.JPG");
        let mode = |mode| std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode));
        let has_picture = || {
            (self.ordered_tiles().iter())
                .find(|tile| tile.key().is_some_and(|key| key.path == path))
                .map(Tile::has_texture)
        };
        self.another_photo(card);
        let locked = mode(0o000);
        self.insert_again(card).await;
        until(WAIT, || {
            self.title() == card.name && self.page() == "files" && has_picture().is_some()
        })
        .await;
        pause(1_000).await;
        let without = has_picture();
        let opened = mode(0o644);
        self.insert_again(card).await;
        let with = until(WAIT, || has_picture() == Some(true)).await;
        self.check(
            locked.is_ok() && opened.is_ok() && without == Some(false) && with,
            &format!(
                "a photo that could not be read has its thumbnail once the card is back: {without:?}"
            ),
        );
    }

    /// Started for the card, the app shows it.
    async fn opened_for(&self, root: &Path) {
        let Some(app) = self.window.application() else {
            return;
        };
        let away = self.title();
        app.open(&[gio::File::for_path(root)], "");
        let shown = until(WAIT, || {
            self.window.shown_source_path().as_deref() == Some(root) && self.page() == "files"
        })
        .await;
        self.check(
            shown,
            &format!("the app started for a card shows it, not {away}"),
        );
    }

    /// The card comes back to a deletion broken off: the new shot waits
    /// until that is settled (UI2-1), and is imported then.
    async fn imported_by_itself(&self, card: &Source) {
        let imports = self.imports();
        let files = std::fs::read_dir(card.path.join("DCIM/100TEST")).map_or(0, Iterator::count);
        let begun = self.window.with_database(|db| {
            let import = db.latest_import().ok().flatten()?;
            db.deletion_starts(import, 1).ok()
        });
        slow::SETTLING_HELD.store(true, Ordering::Relaxed);
        // Held until the system has told of the card meanwhile.
        hold();
        self.insert_again(card).await;
        let read = until(WAIT, || {
            self.window.waits_to_import(&card.path) || self.window.import_is_running()
        })
        .await;
        pause(SETTLE).await;
        let waited = self.window.settles()
            && self.window.waits_to_import(&card.path)
            && !self.window.import_is_running();
        slow::SETTLING_HELD.store(false, Ordering::Relaxed);
        self.check(
            matches!(begun, Some(Some(()))) && read && waited,
            "the new shot of a card that comes back to a deletion broken off waits until that is settled",
        );
        let running = until(WAIT, || self.window.import_is_running()).await;
        self.check(
            running,
            "a card that is inserted is imported from by itself",
        );
        // The system tells of the card too, meanwhile and later.
        let app = self.window.application();
        let tell = || {
            if let Some(app) = &app {
                app.open(&[gio::File::for_path(&card.path)], "");
            }
        };
        tell();
        go_on();
        let done = until(WAIT, || {
            self.page() == "summary" && self.imports() == imports + 1
        })
        .await;
        let names: Vec<PathBuf> = self.on_card(&card.path);
        self.check(
            done && names.len() == 1 && names[0].ends_with("P1000004.JPG"),
            &format!("the new shot of a card that is inserted is imported: {names:?}"),
        );
        tell();
        pause(1_000).await;
        self.shown_from_a_notification().await;
        let now = std::fs::read_dir(card.path.join("DCIM/100TEST")).map_or(0, Iterator::count);
        self.check(
            self.imports() == imports + 1
                && self.page() == "files"
                && self.banner().is_none()
                && now == files,
            &format!(
                "a card is imported from once, and nothing is deleted from it: {:?}",
                self.banner()
            ),
        );
    }

    /// A click on a notification shows its import: the summary, or once that
    /// was left, the details in the Log.
    async fn shown_from_a_notification(&self) {
        let imp = self.imp();
        let import = self.window.with_database(|db| db.latest_import());
        let (Some(Ok(Some(import))), Some(app)) = (import, self.window.application()) else {
            self.check(false, "there is an import to show");
            return;
        };
        let show = || app.activate_action("show-import", Some(&import.to_variant()));
        self.window.show_view("log");
        show();
        let summary = until(WAIT, || {
            imp.view_stack.visible_child_name().as_deref() == Some("import")
                && self.page() == "summary"
        })
        .await;
        self.check(summary, "a notification shows the summary of its import");
        self.leave_summary().await;
        show();
        let details = until(WAIT, || {
            imp.view_stack.visible_child_name().as_deref() == Some("log")
                && imp.journal_shown.borrow().as_ref().map(|i| i.id) == Some(import)
        })
        .await;
        self.check(details, "or its details in the Log");
        self.background_over("the Log goes back to its list").await;
        self.back_to_the_list().await;
        self.window.show_view("import");
    }

    /// A card inserted during an import from a folder waits for its turn
    /// (D77): after the import from a folder that is once its summary is
    /// closed, and then the card is imported by itself.
    async fn busy(&self, card: &Source, folder: &str) {
        let Some(row) = self.in_sidebar(&Target::Source(folder.to_owned())).await else {
            return;
        };
        row.activate();
        let shown = until(WAIT, || self.title() == folder && self.page() == "files").await;
        self.check(shown, &format!("{folder} in the sidebar shows its files"));
        self.activate("win.select-all");
        // Held while the card comes.
        hold();
        self.start_import("counter").await;
        let imports = self.imports();
        self.insert_again(card).await;
        self.expect(
            "a card inserted during another import waits in the sidebar, the window stays at the import",
            || (self.title(), self.page(), self.window.import_is_running()),
            |(title, page, running)| title.contains(folder) && page == "progress" && *running,
        )
        .await;
        go_on();
        let summary = until(WAIT, || {
            self.page() == "summary" && !self.window.import_is_running()
        })
        .await;
        pause(300).await;
        self.check(
            summary && self.window.summary_import().is_some() && self.imports() == imports,
            "after the import from a folder its summary stays, and the card is not imported yet",
        );
        let banner = self.banner_of(card).await;
        self.check(
            queue::says(banner.as_ref(), queue::FOR_THE_SUMMARY)
                && self.imports() == imports
                && !self.window.import_is_running(),
            &format!("the card waits for the summary of the folder to be closed: {banner:?}"),
        );
        // The folder has the shots of the card: one more, new, on the card.
        let new = card.path.join("DCIM/100TEST/P1000010.JPG");
        let made =
            std::fs::read(card.path.join("DCIM/100TEST/P1000004.JPG")).and_then(|mut bytes| {
                bytes.push(0);
                std::fs::write(&new, bytes)
            });
        self.check(made.is_ok(), "the card has a new shot");
        self.activate("win.close-summary");
        self.expect(
            "once that summary is closed the card is imported by itself",
            || {
                let refusal = self.window.refusal_of(&card.path).map(|r| format!("{r:?}"));
                (
                    self.imports(),
                    self.window.shown_source_path().as_deref() == Some(card.path.as_path()),
                    self.banner(),
                    refusal,
                )
            },
            |(n, shown, _, _)| *n == imports + 1 && *shown,
        )
        .await;
        let with_new = self.window.with_database(|db| {
            let import = db.latest_import().ok().flatten()?;
            let files = db.files(import).ok()?;
            Some(
                files
                    .iter()
                    .any(|f| f.source_path.ends_with("P1000010.JPG")),
            )
        });
        self.check(
            with_new == Some(Some(true)),
            "the card is read again at its turn: its new shot is imported",
        );
        self.leave_summary().await;
        let gone = std::fs::remove_file(&new);
        self.window.card_changed(&card.path);
        self.check(gone.is_ok(), "the new shot is gone");
        let Some(row) = self.in_sidebar(&Target::Source(folder.to_owned())).await else {
            return;
        };
        row.activate();
        self.expect(
            "the folder is shown with its files again",
            || (self.title() == folder, self.page()),
            |(shown, page)| *shown && page == "files",
        )
        .await;
    }

    /// An import that ends while another window is the active one is told,
    /// unless the setting says not to; tests/tour.sh counts what was told.
    async fn unseen(&self) {
        let settings = self.window.settings().clone();
        let other = gtk::Window::new();
        other.present();
        let away = until(WAIT, || !self.window.is_active()).await;
        for notify in [false, true] {
            // tests/tour.sh counts what is told.
            let set = settings.set_boolean("notify", notify);
            self.activate("win.select-all");
            self.start_import("date").await;
            let done = until(WAIT, || self.page() == "summary").await;
            self.check(
                away && !self.window.is_active() && set.is_ok() && done,
                &format!("an import ends when another window is active: {notify}"),
            );
            self.leave_summary().await;
        }
        other.destroy();
        self.window.present();
        let back = until(WAIT, || self.window.is_active()).await;
        let quiet = settings.set_boolean("notify", false);
        self.check(back && quiet.is_ok(), "the window is active again");
        // The summary was left with nobody at the window.
        self.imp().shot_list.grab_focus();
    }
}
