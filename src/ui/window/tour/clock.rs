// SPDX-License-Identifier: GPL-3.0-or-later

//! The clock of a camera corrected (D79), in the tour with the test card:
//! a shift typed in the preferences moves the times of its shots at once,
//! one that cannot be read changes nothing, and an import goes by the
//! corrected time, which the summary and the Log tell of. What was imported
//! before stays known.

use super::*;
use crate::ui::preferences::Preferences;

/// The camera of the test card, in three of its four shots: the video has
/// no name of it, and the photo without EXIF no time of it.
const CAMERA: &str = "DC-S5M2";
/// A day less a minute.
const SHIFT: &str = "+23:59:00";

/// What a tile, the summary and the Log say of it, in English and Polish.
fn told() -> [String; 2] {
    [
        format!("Clock of {CAMERA} shifted by {SHIFT}"),
        format!("Zegar {CAMERA} przesunięty o\u{a0}{SHIFT}"),
    ]
}

impl Tour {
    /// The card is shown, all of it imported before.
    pub(super) async fn clock(&self) {
        if self.page() != "files" {
            self.check(false, "the shots are shown for the clock of the camera");
            return;
        }
        self.marks_apart().await;
        self.headers_in_a_line().await;
        let Some(dialog) = self.open_general().await else {
            return;
        };
        let row = || clock_row(&dialog, CAMERA);
        self.expect(
            "the preferences have the clock of the camera, not corrected",
            || row().map(|row| (row.is_mapped(), row.text().to_string())),
            |row| *row == Some((true, "+00:00:00".to_owned())),
        )
        .await;
        let Some(row) = row() else {
            return;
        };
        self.times("as the camera has them", &["09:10", "10:00", "10:05"])
            .await;
        // Changed by the user, the selection stays.
        self.activate("win.select-none");
        self.click_tile(1).await;
        let selected = self.selected();

        row.set_text(SHIFT);
        self.times("by the corrected clock", &["09:09", "09:59", "10:04"])
            .await;
        self.check(
            selected == ".x.." && self.selected() == selected,
            &format!("the selection stays: {selected} {}", self.selected()),
        );
        // As a person types: a letter less, then a wrong one.
        row.delete_text(8, 9);
        let less = (row.text().to_string(), row.has_css_class("error"));
        let mut end = 8;
        row.insert_text("x", &mut end);
        let wrong = (row.text().to_string(), row.has_css_class("error"));
        pause(SETTLE).await;
        let by = self.window.clock_shifts().of(CAMERA);
        self.check(
            less == ("+23:59:0".to_owned(), true)
                && wrong == ("+23:59:0x".to_owned(), true)
                && by == 86_340,
            &format!(
                "a shift that cannot be read is marked, and the last one that could stays: {less:?} {wrong:?} {by}"
            ),
        );
        self.times("still by the corrected clock", &["09:09", "09:59", "10:04"])
            .await;
        // Years later than the photo without a time of the camera, which is
        // the first then, in a session of its own.
        row.set_text("99999:00:00");
        self.check(
            !row.has_css_class("error"),
            "a shift without a sign is right",
        );
        let first = || {
            let list = self.window.shown_list()?;
            let first = list.shots().first()?.main.name.ends_with("/P1000004.JPG");
            Some((first, list.session_range(0), list.session_count()))
        };
        self.expect(
            "the shots are in the order of the corrected clock, and so are the sessions",
            first,
            |first| *first == Some((true, Some(0..1), SESSIONS)),
        )
        .await;
        row.set_text(SHIFT);
        self.times("by the corrected clock again", &["09:09", "09:59", "10:04"])
            .await;
        dialog.close();
        until(WAIT, || self.window.visible_dialog().is_none()).await;

        let tooltips = || -> Vec<(bool, bool)> {
            let told = told();
            let says = |text: &str| told.iter().any(|told| text.contains(told.as_str()));
            (self.ordered_tiles().iter().map(Tile::shown))
                .map(|t| (t.tooltip.as_deref().is_some_and(says), says(&t.accessible)))
                .collect()
        };
        self.expect(
            "the tiles of the camera say so, to a screen reader too, and the one without a time of it does not",
            tooltips,
            |t| *t == [(true, true), (true, true), (true, true), (false, false)],
        )
        .await;
        self.imported_by_the_clock().await;

        // Put back.
        let Some(dialog) = self.open_general().await else {
            return;
        };
        if let Some(row) = clock_row(&dialog, CAMERA) {
            self.check(
                row.text() == SHIFT,
                "the preferences have the shift when they open again",
            );
            row.set_text("");
        }
        self.times("as the camera has them again", &["09:10", "10:00", "10:05"])
            .await;
        dialog.close();
        until(WAIT, || self.window.visible_dialog().is_none()).await;
        self.window.show_view("import");
    }

    /// The shots were imported before, and still are; imported again, they
    /// go to the folder of the next day, and the summary and the Log tell of
    /// the corrected clock.
    async fn imported_by_the_clock(&self) {
        let known = || -> Option<Vec<bool>> {
            let list = self.window.shown_list()?;
            Some(
                list.shots()
                    .iter()
                    .map(crate::shots::Shot::imported)
                    .collect(),
            )
        };
        let before = known();
        self.check(
            before.as_ref().is_some_and(|known| known[..3] == [true; 3]),
            &format!("what was imported before the clock was corrected is known: {before:?}"),
        );
        self.activate("win.select-all");
        self.activate("win.import");
        let panel = self.window.import_panel();
        until(WAIT, || panel.imp().start_button.is_mapped()).await;
        panel.imp().presets.set_active_name(Some("date"));
        self.expect(
            "the import panel shows the path by the corrected clock",
            || panel.imp().preview_row.text(),
            |text| text.contains("2026/2026-10-26/"),
        )
        .await;
        self.window.close_import();
        until(WAIT, || !self.window.import_is_open()).await;
        self.start_import("date").await;
        until(WAIT, || self.page() == "summary").await;
        let label = &self.imp().summary_page.imp().clocks_label;
        self.expect(
            "the summary tells of the corrected clock",
            || (label.is_mapped(), label.text().to_string()),
            |(shown, text)| *shown && told().contains(text),
        )
        .await;
        let places: Vec<String> = (self.latest_files().iter())
            .map(|file| file.target_path.clone())
            .collect();
        let next_day = |path: &&String| path.starts_with("2026/2026-10-26/");
        self.check(
            places.len() == 5 && places.iter().filter(next_day).count() == 4,
            &format!("the copies are in the folder of the corrected day: {places:?}"),
        );
        self.leave_summary().await;
        self.open_latest().await;
        let label = &self.imp().journal_summary.imp().clocks_label;
        self.expect(
            "the details in the Log tell of the corrected clock",
            || (label.is_mapped(), label.text().to_string()),
            |(shown, text)| *shown && told().contains(text),
        )
        .await;
        self.back_to_the_list().await;
        self.window.show_view("import");
    }

    /// The times of the tiles with a time of the camera, `what` they are;
    /// as a clock of 24 hours has them in either language.
    async fn times(&self, what: &str, expected: &[&str]) {
        let seen = || -> Vec<String> {
            (self.ordered_tiles().iter().map(Tile::shown))
                .filter_map(|tile| tile.time)
                .filter(|time| !time.starts_with('~'))
                .map(|time| time.replace('\u{2236}', ":"))
                .collect()
        };
        self.expect(&format!("the times are {what}"), seen, |times| {
            *times == expected
        })
        .await;
    }

    /// Opens the first page of the preferences.
    async fn open_general(&self) -> Option<Preferences> {
        self.window.show_preferences("general");
        until(WAIT, || self.window.open_preferences().is_some()).await;
        let dialog = self.window.open_preferences();
        self.check(dialog.is_some(), "the preferences are open");
        dialog
    }

    /// The name of a camera reads as it is, with the marks of markup in it.
    pub(super) async fn clock_of_a_strange_name(&self, dialog: &Preferences) {
        let settings = self.window.settings().clone();
        let mut shifts = self.window.clock_shifts();
        shifts.set("R&D <1>", 90);
        shifts.save(&settings);
        self.window.show_cameras(dialog);
        let read = || -> Option<(Vec<String>, String)> {
            let row = clock_row(dialog, "R&D <1>")?;
            let labels = find_all::<gtk::Label>(row.upcast_ref());
            let texts = labels.iter().map(|l| l.text().to_string()).collect();
            Some((texts, row.text().to_string()))
        };
        self.expect("the name of a camera reads as it is", read, |read| {
            read.as_ref().is_some_and(|(texts, shift)| {
                let reads = |title: &str| texts.iter().any(|t| t == title);
                (reads("Shift for R&D <1>") || reads("Przesunięcie dla R&D <1>"))
                    && shift == "+00:01:30"
            })
        })
        .await;
        settings.reset("clock-shifts");
        self.window.show_cameras(dialog);
        let group = &dialog.imp().clocks_group;
        let cameras = self.card.is_some() || self.folder.is_some();
        self.check(
            group.is_visible() == cameras && clock_row(dialog, "R&D <1>").is_none(),
            "without a camera there is no clock to correct",
        );
    }
}

/// The field of the clock of `camera` in `dialog`.
fn clock_row(dialog: &Preferences, camera: &str) -> Option<adw::EntryRow> {
    let rows = dialog.imp().clock_rows.borrow();
    rows.iter()
        .find(|row| {
            let camera = glib::markup_escape_text(camera);
            row.title().ends_with(&format!(" {camera}"))
        })
        .cloned()
}
