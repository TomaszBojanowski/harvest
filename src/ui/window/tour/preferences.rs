// SPDX-License-Identifier: GPL-3.0-or-later

//! The preferences in the tour (D64): each of their pages with what can be
//! clicked on it, and each of their settings as it shows in the window.

use super::*;
use crate::ui::preferences::Preferences;

impl Tour {
    /// “Preferences” of the main menu opens them; what can be clicked on
    /// each page is known, and a setting changed shows at once.
    pub(super) async fn preferences(&self) {
        let action = WidgetExt::activate_action(
            &self.window,
            "win.preferences",
            Some(&"general".to_variant()),
        );
        self.check(action.is_ok(), "the action of the preferences is there");
        let opened = until(WAIT, || self.window.open_preferences().is_some()).await;
        self.check(opened, "win.preferences opens the preferences");
        let Some(dialog) = self.window.open_preferences() else {
            return;
        };
        let mut general = vec![
            Target::ChangeDestination,
            Target::SessionBreak,
            Target::ImportRaw,
            Target::Notify,
        ];
        // The test card names its camera.
        if self.card.is_some() || self.folder.is_some() {
            general.push(Target::ClockShift);
        }
        self.page_of(&dialog, "general", &general).await;
        self.clock_of_a_strange_name(&dialog).await;
        self.general(&dialog).await;
        if self.page() == "files" {
            self.import_raw(&dialog).await;
        }
        let names = [
            Target::PhotoPattern,
            Target::VideoPattern,
            Target::TokensLink,
            Target::SavePattern,
            Target::NextNumber,
            Target::CounterDigits,
        ];
        self.page_of(&dialog, "names", &names).await;
        self.names(&dialog).await;
        self.saved_patterns(&dialog, &names).await;
        self.counter(&dialog);
        self.page_of(&dialog, "metadata", &[Target::TemplateFields])
            .await;
        self.immich(&dialog).await;
        let card = [Target::EjectSwitch, Target::AfterUpload, Target::AutoImport];
        self.page_of(&dialog, "card", &card).await;
        self.card_page(&dialog).await;
        dialog.close();
        let closed = until(WAIT, || self.window.visible_dialog().is_none()).await;
        self.check(closed, "the preferences close");
    }

    /// “Delete Only After the Upload” needs a server, but can be turned off
    /// without one.
    async fn card_page(&self, dialog: &Preferences) {
        let settings = self.window.settings();
        let row = &dialog.imp().after_upload_row;
        let server = settings.string("immich-server");
        let what = "“Delete Only After the Upload” needs a server";
        let without = settings.set_string("immich-server", "");
        let off = self
            .expect(
                &format!("{what}: off without one"),
                || row.is_sensitive(),
                |on| !*on,
            )
            .await;
        let on = settings.set_boolean("delete-after-upload", true);
        let can_be_turned_off = self
            .expect(
                &format!("{what}: set, it can be turned off"),
                || (row.is_sensitive(), row.is_active()),
                |(sensitive, active)| *sensitive && *active,
            )
            .await;
        row.set_active(false);
        let off_again = self
            .expect(
                &format!("{what}: turned off, it is off"),
                || (row.is_sensitive(), settings.boolean("delete-after-upload")),
                |(sensitive, set)| !sensitive && !set,
            )
            .await;
        let with = settings.set_string("immich-server", "https://photos.example.org");
        let with_one = self
            .expect(
                &format!("{what}: on with one"),
                || row.is_sensitive(),
                |on| *on,
            )
            .await;
        self.check(
            without.is_ok()
                && on.is_ok()
                && with.is_ok()
                && off
                && can_be_turned_off
                && off_again
                && with_one,
            what,
        );
        let back = settings.set_string("immich-server", &server);
        self.check(back.is_ok(), "the server is put back");
    }

    /// “Edit the Template” of the import panel opens the preferences on its
    /// page; the template written there is that of the next import, and the
    /// switches of both are one.
    pub(super) async fn template_of_the_preferences(&self) {
        self.activate("win.import");
        until(WAIT, || self.window.import_is_open()).await;
        let found = self
            .survey("the import panel", || self.import_targets(&[]))
            .await;
        let button = found
            .into_iter()
            .find(|(t, _)| *t == Target::EditTemplate)
            .map(|(_, w)| w);
        if let Some(button) = button {
            button.activate();
        }
        let opened = until(WAIT, || self.window.open_preferences().is_some()).await;
        let dialog = self.window.open_preferences();
        let page = dialog.as_ref().and_then(|d| d.visible_page_name());
        self.check(
            opened && page.as_deref() == Some("metadata"),
            &format!("\"Edit the Template\" opens the page of the template: {page:?}"),
        );
        let Some(dialog) = dialog else {
            return;
        };
        let panel = self.window.import_panel();
        let before = panel.template();
        dialog.imp().template_row.set_active(true);
        dialog.imp().template_author.set_text("Anna");
        self.check(
            before.is_none()
                && panel.imp().template_row.is_active()
                && panel.template().is_some_and(|t| t.author == "Anna"),
            "the template of the preferences is that of the import panel",
        );
        dialog.close();
        let closed = until(WAIT, || self.window.visible_dialog().is_none()).await;
        self.check(closed, "the preferences close over the import panel");
        self.window.close_import();
        let closed = until(WAIT, || !self.window.import_is_open()).await;
        self.check(closed, "the import panel closes");
    }

    /// Shows the page `name` of `dialog`, where `expected` can be clicked,
    /// with what is on every page.
    pub(super) async fn page_of(&self, dialog: &Preferences, name: &str, expected: &[Target]) {
        dialog.set_visible_page_name(name);
        let mut targets = vec![Target::Close, Target::PreferencesSearch];
        targets.extend(
            page_titles(dialog.upcast_ref())
                .into_iter()
                .map(Target::PreferencesPage),
        );
        targets.extend_from_slice(expected);
        // In a narrow window the dialog is a sheet that slides in; the survey
        // waits for it.
        self.survey_in(
            dialog.upcast_ref(),
            &format!("the preferences, {name}"),
            || targets.clone(),
        )
        .await;
    }

    /// The patterns: a change shows in the import panel, one that cannot
    /// work says why and is not saved, and the videos get one of their own.
    async fn names(&self, dialog: &Preferences) {
        let inner = dialog.imp();
        let panel = self.window.import_panel();
        let settings = self.window.settings();
        let before = settings.string("path-pattern");
        inner.pattern_row.set_text("{YYYY}/{counter}{ext}");
        let text = inner.preview_row.text();
        self.check(
            text.contains("2026/") && panel.pattern_text() == "{YYYY}/{counter}{ext}",
            &format!("a pattern of the preferences shows in the import panel: {text}"),
        );
        inner.pattern_row.set_text("{nope}{ext}");
        let text = inner.preview_row.text();
        self.check(
            text.contains("{nope}")
                && inner.pattern_row.has_css_class("error")
                && settings.string("path-pattern") == "{YYYY}/{counter}{ext}",
            &format!("a pattern that cannot work says why and is not saved: {text}"),
        );
        self.tokens_of(&inner.preview_row.imp().tokens_label).await;

        inner.videos_row.set_enable_expansion(true);
        inner.videos_row.set_expanded(true);
        inner.video_pattern_row.set_text("{type}/{name}{ext}");
        self.expect(
            "the videos have a pattern of their own",
            || {
                (
                    inner.video_preview_row.text().to_string(),
                    panel.video_pattern_text(),
                )
            },
            |(text, pattern)| {
                text.contains("/P1021395.MP4") && pattern.as_deref() == Some("{type}/{name}{ext}")
            },
        )
        .await;
        inner.videos_row.set_enable_expansion(false);
        self.check(
            panel.video_pattern_text().is_none(),
            "without it they go by that of the photos",
        );
        inner.pattern_row.set_text(&before);
        self.check(
            settings.string("path-pattern") == before && panel.pattern_text() == before,
            &format!("the pattern is set back: {before}"),
        );
    }

    /// “Add Current Pattern” saves it under a name; a click uses it, and
    /// “Remove” forgets it.
    async fn saved_patterns(&self, dialog: &Preferences, names: &[Target]) {
        let inner = dialog.imp();
        let current = inner.pattern_row.text();
        let rows = || inner.pattern_rows.borrow().clone();
        inner.save_pattern_row.emit_by_name::<()>("activated", &[]);
        let asked = until(WAIT, || {
            self.window
                .visible_dialog()
                .is_some_and(|d| d.is::<adw::AlertDialog>())
        })
        .await;
        let question = self
            .window
            .visible_dialog()
            .and_downcast::<adw::AlertDialog>();
        let (Some(question), true) = (question, asked) else {
            self.check(false, "the pattern to save asks for its name");
            return;
        };
        let entry = || {
            question
                .extra_child()
                .and_then(|c| find_all::<adw::EntryRow>(&c).into_iter().next())
        };
        let save = || {
            find_all::<gtk::Button>(question.upcast_ref())
                .into_iter()
                .find(|b| b.has_css_class("suggested-action"))
        };
        self.expect(
            "the question has the field of the name and the button that saves",
            || (entry().is_some(), save().is_some()),
            |(entry, save)| *entry && *save,
        )
        .await;
        let entry = entry();
        let waits = !question.is_response_enabled("save");
        if let Some(entry) = entry {
            entry.set_text("Hel & Jurata");
        }
        self.check(
            waits && question.is_response_enabled("save"),
            "a pattern to save needs a name",
        );
        if let Some(save) = save() {
            save.emit_clicked();
        }
        until(WAIT, || self.window.open_preferences().is_some()).await;
        // As they read, without the markup.
        let told = || -> Vec<String> {
            rows()
                .iter()
                .flat_map(|r| find_all::<gtk::Label>(r.upcast_ref()))
                .map(|l| l.text().to_string())
                .collect()
        };
        self.expect("the pattern is saved", told, |told| {
            *told == ["Hel & Jurata", current.as_str()]
        })
        .await;
        let saved = rows();
        let mut expected = names.to_vec();
        expected.extend([Target::SavedPattern, Target::RemovePattern]);
        self.page_of(dialog, "names", &expected).await;
        inner.pattern_row.set_text("{name}{ext}");
        if let Some(row) = saved.first() {
            ActionRowExt::activate(row);
        }
        self.check(
            inner.pattern_row.text() == current,
            "a click on a saved pattern uses it",
        );
        let remove = saved
            .first()
            .and_then(|r| find_all::<gtk::Button>(r.upcast_ref()).into_iter().next());
        if let Some(remove) = remove {
            remove.emit_clicked();
        }
        self.check(rows().is_empty(), "\"Remove\" forgets a saved pattern");
    }

    /// The import panel, which is open, offers the saved patterns by name
    /// (D64): a click uses one, and the one in the field is marked.
    pub(super) async fn saved_choices(&self) {
        let panel = self.window.import_panel();
        let settings = self.window.settings();
        let before = panel.pattern_text();
        let saved = vec![
            ("Trips".to_owned(), "{YYYY}/{name}{ext}".to_owned()),
            ("Family".to_owned(), "{date}/{name}{ext}".to_owned()),
        ];
        self.check(
            settings.set("patterns", &saved).is_ok(),
            "two patterns are saved",
        );
        self.survey("the panel with saved patterns", || {
            self.import_targets(&[Target::SavedChoice])
        })
        .await;
        let buttons: Vec<gtk::ToggleButton> = panel
            .imp()
            .saved
            .borrow()
            .iter()
            .map(|(_, button)| button.clone())
            .collect();
        let names =
            || -> Vec<String> { buttons.iter().flat_map(|b| texts(b.upcast_ref())).collect() };
        let active = || -> Vec<bool> { buttons.iter().map(|b| b.is_active()).collect() };
        self.expect(
            "the panel offers the saved patterns by name",
            || (names(), active()),
            |(names, active)| *names == ["Trips", "Family"] && *active == [false, false],
        )
        .await;
        // The second click leaves the one in the field marked.
        for _ in 0..2 {
            if let Some(button) = buttons.get(1) {
                button.emit_clicked();
            }
            self.check(
                panel.pattern_text() == "{date}/{name}{ext}"
                    && settings.string("path-pattern") == "{date}/{name}{ext}"
                    && active() == [false, true],
                &format!("a saved pattern is chosen in the panel: {:?}", active()),
            );
        }
        panel.imp().presets.set_active_name(Some("date"));
        self.check(
            active() == [false, false] && panel.pattern_text() == before,
            &format!("a preset takes the mark away: {:?}", active()),
        );
        // Names too long for one line.
        let long: Vec<(String, String)> = ["Trips", "Family", "Birds", "Concerts", "Work"]
            .map(|name| {
                (
                    format!("{name}, year and place"),
                    format!("{name}/{{name}}{{ext}}"),
                )
            })
            .to_vec();
        self.check(
            settings.set("patterns", &long).is_ok(),
            "five patterns with long names are saved",
        );
        self.expect(
            "the saved patterns are in lines from one edge, under their title",
            || Lines::of(&panel.imp().saved_row),
            |lines| (lines.as_ref()).is_some_and(|l| l.lines.len() > 1 && l.are_even()),
        )
        .await;
        settings.reset("patterns");
        self.check(
            !panel.imp().saved_row.is_visible(),
            "with nothing saved the panel offers nothing",
        );
    }

    /// The digits of the counter, and its next number, also lower, with a
    /// warning when numbers may have been used (D67).
    fn counter(&self, dialog: &Preferences) {
        let inner = dialog.imp();
        inner.counter_digits.set_value(6.0);
        self.check(
            self.window.import_panel().counter_digits() == 6,
            "the digits of the counter go to the import",
        );
        inner.counter_digits.set_value(4.0);
        let numbers = || {
            self.window
                .with_database(|db| Some((db.next_number().ok()?, db.given_numbers().ok()?)))
                .flatten()
                .unwrap_or_default()
        };
        let (next, given) = numbers();
        for number in [given + 1, given.saturating_sub(1).max(1), next] {
            inner.next_number.set_value(number as f64);
            let warns = inner.next_number.has_css_class("warning");
            let subtitle = inner.next_number.subtitle().unwrap_or_default();
            self.check(
                numbers() == (number, given)
                    && warns == (number < given)
                    && warns == subtitle.contains(&number.to_string()),
                &format!("the next number {number} of those given below {given}: {subtitle:?}"),
            );
        }
    }

    /// “Import RAW” (D65): without it the pair is one file in the bar and
    /// in the import panel at once, and its tile keeps its badge; the
    /// selection the user changed stays, both ways.
    async fn import_raw(&self, dialog: &Preferences) {
        let row = &dialog.imp().import_raw;
        self.activate("win.select-all");
        for (on, files) in [(false, 4), (true, 5)] {
            row.set_active(on);
            let counted = || {
                self.window
                    .shown_list()
                    .map(|l| selected_files(l.shots(), &l.selection()).0)
            };
            // The tiles of the shots listed again show their badges once drawn.
            let badges = || {
                find_all::<Tile>(self.imp().shot_list.upcast_ref())
                    .iter()
                    .flat_map(|t| texts(t.upcast_ref()))
                    .filter(|t| t == RAW_BADGE)
                    .count()
            };
            self.expect(
                &format!("\"Import RAW\" {on}: files, the bar, pairs, the selection"),
                || {
                    let bar = Some(self.window.bar_label()) == self.window.expected_bar_label();
                    (counted(), bar, badges(), self.selected())
                },
                |(counted, bar, badges, selected)| {
                    *counted == Some(files)
                        && *bar
                        && *badges == 1
                        && *selected == "x".repeat(SHOTS)
                },
            )
            .await;
        }
    }

    /// The destination as the sidebar shows it, and the break between
    /// sessions, which lists the shots again.
    async fn general(&self, dialog: &Preferences) {
        let inner = dialog.imp();
        let folder = self.imp().destination_item.title().unwrap_or_default();
        let told = until(WAIT, || {
            let subtitle = inner.folder_row.subtitle().unwrap_or_default();
            subtitle.starts_with(folder.as_str()) && subtitle.contains(" · ")
        })
        .await;
        self.check(
            told,
            &format!(
                "the preferences tell the destination and its space: {:?}",
                inner.folder_row.subtitle()
            ),
        );
        if self.page() != "files" {
            return;
        }
        let sessions = || self.window.shown_list().map(|l| l.session_count());
        let selected = self.selected();
        let spin = &inner.session_break;
        let first = spin.value();
        spin.set_value(45.0);
        let more = until(WAIT, || {
            sessions() == Some(SESSIONS + 1) && self.selected() == selected
        })
        .await;
        self.check(
            first == 90.0 && more,
            &format!(
                "a shorter break makes more sessions and keeps the selection: {first} min, {:?} {}",
                sessions(),
                self.selected()
            ),
        );
        spin.set_value(90.0);
        let back = until(WAIT, || {
            sessions() == Some(SESSIONS) && self.selected() == selected
        })
        .await;
        self.check(
            back,
            &format!("the break set back: {:?} {}", sessions(), self.selected()),
        );
    }
}

/// What `widget` of the preferences is.
pub(super) fn target(widget: &gtk::Widget, dialog: &Preferences) -> Option<Target> {
    let inner = dialog.imp();
    let rows: [(&gtk::Widget, Target); 24] = [
        (inner.after_upload_row.upcast_ref(), Target::AfterUpload),
        (inner.auto_import_row.upcast_ref(), Target::AutoImport),
        (inner.notify_row.upcast_ref(), Target::Notify),
        (inner.eject_row.upcast_ref(), Target::EjectSwitch),
        (inner.auto_row.upcast_ref(), Target::AutoUpload),
        (inner.album_row.upcast_ref(), Target::AlbumName),
        (inner.stacks_row.upcast_ref(), Target::StackPairs),
        (inner.server_row.upcast_ref(), Target::ServerAddress),
        (inner.key_row.upcast_ref(), Target::ApiKey),
        (inner.check_row.upcast_ref(), Target::CheckConnection),
        (inner.disconnect_row.upcast_ref(), Target::Disconnect),
        (inner.import_raw.upcast_ref(), Target::ImportRaw),
        (inner.template_row.upcast_ref(), Target::TemplateFields),
        (inner.template_author.upcast_ref(), Target::TemplateFields),
        (inner.template_rights.upcast_ref(), Target::TemplateFields),
        (inner.template_keywords.upcast_ref(), Target::TemplateFields),
        (inner.template_place.upcast_ref(), Target::TemplateFields),
        (
            inner.template_description.upcast_ref(),
            Target::TemplateFields,
        ),
        (inner.session_break.upcast_ref(), Target::SessionBreak),
        (inner.pattern_row.upcast_ref(), Target::PhotoPattern),
        (inner.videos_row.upcast_ref(), Target::VideoPattern),
        (inner.save_pattern_row.upcast_ref(), Target::SavePattern),
        (inner.next_number.upcast_ref(), Target::NextNumber),
        (inner.counter_digits.upcast_ref(), Target::CounterDigits),
    ];
    for (row, target) in rows {
        if widget == row || widget.is_ancestor(row) {
            return Some(target);
        }
    }
    let clocks = inner.clock_rows.borrow();
    if clocks
        .iter()
        .any(|row| widget == row.upcast_ref::<gtk::Widget>() || widget.is_ancestor(row))
    {
        return Some(Target::ClockShift);
    }
    for row in inner.pattern_rows.borrow().iter() {
        if widget == row.upcast_ref::<gtk::Widget>() {
            return Some(Target::SavedPattern);
        }
        if widget.is_ancestor(row) {
            return Some(Target::RemovePattern);
        }
    }
    let switcher = widget
        .ancestor(adw::ViewSwitcher::static_type())
        .or_else(|| widget.ancestor(adw::ViewSwitcherBar::static_type()));
    if switcher.is_some() {
        return texts(widget)
            .into_iter()
            .next()
            .map(Target::PreferencesPage);
    }
    if let Some(button) = widget.downcast_ref::<gtk::ToggleButton>()
        && button.icon_name().as_deref() == Some("edit-find-symbolic")
    {
        return Some(Target::PreferencesSearch);
    }
    let action = widget
        .dynamic_cast_ref::<gtk::Actionable>()
        .and_then(|a| a.action_name())?;
    match action.as_str() {
        "window.close" | "sheet.close" => Some(Target::Close),
        "win.choose-destination" => Some(Target::ChangeDestination),
        _ => None,
    }
}

/// The titles of the pages under `root`, those not shown too.
fn page_titles(root: &gtk::Widget) -> Vec<String> {
    if let Some(page) = root.downcast_ref::<adw::PreferencesPage>() {
        // The results of the search are a page without a title.
        let title = page.title().to_string();
        return Some(title).filter(|t| !t.is_empty()).into_iter().collect();
    }
    let mut found = Vec::new();
    let mut child = root.first_child();
    while let Some(widget) = child {
        found.extend(page_titles(&widget));
        child = widget.next_sibling();
    }
    found
}
