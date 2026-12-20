// SPDX-License-Identifier: GPL-3.0-or-later

//! The shots imported already hidden (D85), in the tour with the test card:
//! “Hide Already Imported” of the menu of the bar takes those that are on
//! disk out of the list and says how many they are, whatever was selected;
//! with the rest imported too a page says so, and its “Show” brings all of
//! them back, cleared. During an import of the card it hides at once the
//! shots of another source.

use super::*;

impl Tour {
    /// The names of the shots listed, with `i` for one imported already.
    fn listed(&self) -> Vec<String> {
        let list = self.window.shown_list();
        let shots = list.iter().flat_map(|list| list.shots());
        shots
            .map(|shot| {
                let mark = if shot.imported() { " i" } else { "" };
                format!("{}{mark}", shot.main.name)
            })
            .collect()
    }

    /// The line under the list, while it shows.
    fn scan_note(&self) -> Option<String> {
        let note = &self.imp().scan_note;
        note.is_mapped().then(|| note.label().to_string())
    }

    /// The setting, as the check mark in the menu shows it.
    fn hides(&self) -> Option<bool> {
        let action = self.window.lookup_action("hide-imported")?;
        action.state()?.get()
    }

    pub(super) async fn hiding(&self) {
        let pictures = glib::home_dir().join("Pictures");
        let Some(list) = self.window.shown_list() else {
            self.check(false, "the shots are shown before some are hidden");
            return;
        };
        let names = self.listed();
        let Some(first) =
            (list.shots().iter()).position(|shot| shot.main.key.is_some() && shot.raw.is_none())
        else {
            self.check(false, "a shot with a key alone");
            return;
        };
        let file = list.shots()[first].main.path.clone();
        // Those of the shots left, a RAW+JPG pair with both.
        let files_left: usize = (list.shots().iter().enumerate())
            .filter(|(shot, _)| *shot != first)
            .map(|(_, shot)| 1 + usize::from(shot.raw.is_some()))
            .sum();
        let copy = pictures.join(file.file_name().unwrap_or_default());
        let copied = std::fs::copy(&file, &copy).is_ok();
        let pass = || self.window.look_through_again(vec![pictures.clone()]);
        let _ = pass().recv().await;
        self.activate("win.select-all");
        let mut marked = names.clone();
        marked[first].push_str(" i");
        self.expect(
            "an imported shot is listed, and selected with \"Select All\"",
            || (copied, self.listed(), self.selected(), self.scan_note()),
            |(c, l, s, note)| *c && *l == marked && *s == "x".repeat(SHOTS) && note.is_none(),
        )
        .await;

        let mut left = names.clone();
        left.remove(first);
        let count = |note: &Option<String>, n: &str| {
            let words = ["hidden", "Ukryto"];
            (note.as_ref())
                .is_some_and(|text| text.contains(n) && words.iter().any(|w| text.contains(w)))
        };
        let all_left = "x".repeat(SHOTS - 1);
        self.activate("win.hide-imported");
        self.expect(
            "hidden, it is neither listed nor selected, and the window says how many are",
            || (self.listed(), self.selected(), self.scan_note()),
            |(l, s, note)| *l == left && *s == all_left && count(note, "1"),
        )
        .await;
        self.activate("win.select-none");
        self.activate("win.select-all");
        self.expect(
            "\"Select All\" takes the shots listed alone",
            || (self.selected(), self.window.bar_label()),
            |(s, label)| *s == all_left && Some(label) == self.window.expected_bar_label().as_ref(),
        )
        .await;

        self.start_import("date").await;
        until(WAIT, || self.page() == "summary").await;
        let records = self.latest_files();
        self.check(
            records.len() == files_left && !records.iter().any(|r| file.ends_with(&r.source_path)),
            &format!("the hidden shot is not imported: {} files", records.len()),
        );
        self.imp().summary_page.done_button().activate();
        let button = self.imp().show_imported_button.get();
        self.expect(
            "with nothing new a page says so, its button has the focus",
            || (self.page(), self.listed(), button.has_focus()),
            |(page, l, focus)| page == "all-imported" && l.is_empty() && *focus,
        )
        .await;
        self.survey("the page of a card with nothing new", || {
            self.import_targets(&[Target::ShowImported])
        })
        .await;
        button.activate();
        let imported: Vec<String> = names.iter().map(|name| format!("{name} i")).collect();
        self.expect(
            "\"Show\" lists them all again, cleared",
            || {
                let focus = RootExt::focus(&self.window).map(|f| f.type_().name());
                let seen = (self.listed(), self.selected(), self.scan_note());
                (self.page(), seen, self.hides(), focus)
            },
            |(page, (l, s, note), hides, focus)| {
                page == "files"
                    && *l == imported
                    && *s == ".".repeat(SHOTS)
                    && note.is_none()
                    && *hides == Some(false)
                    && focus.as_deref() == Some("HarvestTile")
            },
        )
        .await;

        let mut gone = std::fs::remove_file(&copy).is_ok();
        for record in &records {
            let copy = self.window.destination().join(&record.target_path);
            gone &= std::fs::remove_file(copy).is_ok();
        }
        let _ = pass().recv().await;
        self.expect(
            "the copies gone from the disk, the shots are new again",
            || (gone, self.listed()),
            |(g, l)| *g && *l == names,
        )
        .await;
        self.activate("win.select-all");
        self.hiding_during_an_import(&pictures).await;
    }

    /// While the source shown is imported, the other one with the same
    /// files, the card or the folder, is shown: a shot of it on disk is
    /// hidden and shown again at once, not after the end of the import.
    async fn hiding_during_an_import(&self, pictures: &std::path::Path) {
        let (Some(folder), Some(card)) = (self.listed_folder(), self.card.clone()) else {
            return;
        };
        let imported = self.title();
        let other = if imported == folder { card } else { folder };
        let Some(list) = self.window.shown_list() else {
            return;
        };
        let file = list.shots()[0].main.path.clone();
        let copy = pictures.join(file.file_name().unwrap_or_default());
        let copied = std::fs::copy(&file, &copy).is_ok();
        let _ = self
            .window
            .look_through_again(vec![pictures.to_owned()])
            .recv()
            .await;
        hold();
        self.start_import("date").await;
        let Some(row) = self.in_sidebar(&Target::Source(other.clone())).await else {
            go_on();
            return;
        };
        row.activate();
        let shown = until(WAIT, || self.title() == other && self.page() == "files").await;
        self.check(
            copied && shown,
            &format!("a copy is on disk, and {other} is shown during the import of {imported}"),
        );
        self.activate("win.hide-imported");
        self.expect(
            "during an import, hiding takes a shot of another source away at once",
            || (self.window.import_is_running(), self.listed().len()),
            |(running, listed)| *running && *listed == SHOTS - 1,
        )
        .await;
        self.activate("win.hide-imported");
        self.expect(
            "and shows it again at once",
            || (self.window.import_is_running(), self.listed().len()),
            |(running, listed)| *running && *listed == SHOTS,
        )
        .await;
        go_on();
        until(WAIT, || !self.window.import_is_running()).await;
        let records = self.latest_files();
        let mut gone = std::fs::remove_file(&copy).is_ok();
        for record in &records {
            let copy = self.window.destination().join(&record.target_path);
            gone &= std::fs::remove_file(copy).is_ok();
        }
        if let Some(row) = self.in_sidebar(&Target::Source(imported.clone())).await {
            row.activate();
        }
        self.leave_summary().await;
        let _ = self
            .window
            .look_through_again(vec![pictures.to_owned()])
            .recv()
            .await;
        self.expect(
            "the copies of that import gone, its shots are new again",
            || (gone, self.title(), self.listed()),
            |(g, title, listed)| {
                *g && *title == imported && listed.iter().all(|name| !name.ends_with(" i"))
            },
        )
        .await;
        self.activate("win.select-all");
    }
}
