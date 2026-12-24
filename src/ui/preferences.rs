// SPDX-License-Identifier: GPL-3.0-or-later

//! The preferences (D64; docs/makiety/README.md, 11): what does not change
//! from one import to another. Each row writes its setting at once; the
//! window and the import panel follow the settings. The next number of the
//! counter is in the database: the window shows and sets it.

mod immich;

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::BTreeSet;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::gettext;
use gtk::{gio, glib};

use crate::clock_shift::{self, Shifts};
use crate::dates::LocalTime;
use crate::on_disk::OnDisk;
use crate::pattern::PatternError;
use crate::scan::{DateSource, Kind, MediaFile, Taken};
use crate::ui::import_panel::preview_path;
use crate::ui::path_preview::{PathPreview, read_pattern, saved_patterns};

mod imp {
    use super::*;

    #[derive(Default, gtk::CompositeTemplate)]
    #[template(resource = "/me/bojanowski/Harvest/ui/preferences.ui")]
    pub(crate) struct Preferences {
        #[template_child]
        pub(crate) folder_row: TemplateChild<adw::ActionRow>,
        #[template_child]
        pub(crate) session_break: TemplateChild<adw::SpinRow>,
        #[template_child]
        pub(crate) clocks_group: TemplateChild<adw::PreferencesGroup>,
        #[template_child]
        pub(crate) import_raw: TemplateChild<adw::SwitchRow>,
        #[template_child]
        pub(crate) pattern_row: TemplateChild<adw::EntryRow>,
        #[template_child]
        pub(crate) preview_row: TemplateChild<PathPreview>,
        #[template_child]
        pub(crate) videos_row: TemplateChild<adw::ExpanderRow>,
        #[template_child]
        pub(crate) video_pattern_row: TemplateChild<adw::EntryRow>,
        #[template_child]
        pub(crate) video_preview_row: TemplateChild<PathPreview>,
        #[template_child]
        pub(crate) patterns_group: TemplateChild<adw::PreferencesGroup>,
        #[template_child]
        pub(crate) save_pattern_row: TemplateChild<adw::ButtonRow>,
        #[template_child]
        pub(crate) next_number: TemplateChild<adw::SpinRow>,
        #[template_child]
        pub(crate) counter_digits: TemplateChild<adw::SpinRow>,
        #[template_child]
        pub(crate) template_row: TemplateChild<adw::SwitchRow>,
        #[template_child]
        pub(crate) template_author: TemplateChild<adw::EntryRow>,
        #[template_child]
        pub(crate) template_rights: TemplateChild<adw::EntryRow>,
        #[template_child]
        pub(crate) template_keywords: TemplateChild<adw::EntryRow>,
        #[template_child]
        pub(crate) template_place: TemplateChild<adw::EntryRow>,
        #[template_child]
        pub(crate) template_description: TemplateChild<adw::EntryRow>,
        #[template_child]
        pub(crate) server_row: TemplateChild<adw::EntryRow>,
        #[template_child]
        pub(crate) key_row: TemplateChild<adw::PasswordEntryRow>,
        #[template_child]
        pub(crate) connection_row: TemplateChild<adw::ActionRow>,
        #[template_child]
        pub(crate) connection_stack: TemplateChild<gtk::Stack>,
        #[template_child]
        pub(crate) check_row: TemplateChild<adw::ButtonRow>,
        #[template_child]
        pub(crate) upload_group: TemplateChild<adw::PreferencesGroup>,
        #[template_child]
        pub(crate) auto_row: TemplateChild<adw::SwitchRow>,
        #[template_child]
        pub(crate) album_row: TemplateChild<adw::EntryRow>,
        #[template_child]
        pub(crate) stacks_row: TemplateChild<adw::SwitchRow>,
        #[template_child]
        pub(crate) eject_row: TemplateChild<adw::SwitchRow>,
        #[template_child]
        pub(crate) after_upload_row: TemplateChild<adw::SwitchRow>,
        #[template_child]
        pub(crate) auto_import_row: TemplateChild<adw::SwitchRow>,
        #[template_child]
        pub(crate) notify_row: TemplateChild<adw::SwitchRow>,
        #[template_child]
        pub(crate) disconnect_group: TemplateChild<adw::PreferencesGroup>,
        #[template_child]
        pub(crate) disconnect_row: TemplateChild<adw::ButtonRow>,
        /// The check of the connection whose result counts.
        pub(crate) check_turn: Cell<u32>,
        /// The person typed the key in the field; otherwise it is the one
        /// of the keyring.
        pub(crate) key_typed: Cell<bool>,
        /// Called once a key is saved in the keyring or taken out of it.
        pub(crate) key_saved: RefCell<Option<Box<dyn Fn()>>>,
        pub(crate) settings: OnceCell<gio::Settings>,
        /// The rows of the saved patterns.
        pub(crate) pattern_rows: RefCell<Vec<adw::ActionRow>>,
        /// The rows of the cameras.
        pub(crate) clock_rows: RefCell<Vec<adw::EntryRow>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Preferences {
        const NAME: &'static str = "HarvestPreferences";
        type Type = super::Preferences;
        type ParentType = adw::PreferencesDialog;

        fn class_init(klass: &mut Self::Class) {
            PathPreview::ensure_type();
            klass.bind_template();
            klass.install_action("preferences.check-connection", None, |dialog, _, _| {
                dialog.check_connection();
            });
            klass.install_action("preferences.disconnect", None, |dialog, _, _| {
                dialog.disconnect_server();
            });
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for Preferences {}
    impl WidgetImpl for Preferences {}
    impl AdwDialogImpl for Preferences {}
    impl PreferencesDialogImpl for Preferences {}
}

glib::wrapper! {
    pub(crate) struct Preferences(ObjectSubclass<imp::Preferences>)
        @extends adw::PreferencesDialog, adw::Dialog, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget, gtk::ShortcutManager;
}

impl Preferences {
    /// The dialog for `settings`.
    pub(crate) fn new(settings: &gio::Settings) -> Self {
        let dialog: Self = glib::Object::new();
        let _ = dialog.imp().settings.set(settings.clone());
        let imp = dialog.imp();
        settings
            .bind("session-break", &*imp.session_break, "value")
            .build();
        settings
            .bind("import-raw", &*imp.import_raw, "active")
            .build();
        settings
            .bind("counter-digits", &*imp.counter_digits, "value")
            .build();
        settings
            .bind(
                "video-pattern-enabled",
                &*imp.videos_row,
                "enable-expansion",
            )
            .build();
        settings
            .bind("template-enabled", &*imp.template_row, "active")
            .build();
        for (key, row) in [
            ("template-author", &imp.template_author),
            ("template-rights", &imp.template_rights),
            ("template-keywords", &imp.template_keywords),
            ("template-place", &imp.template_place),
            ("template-description", &imp.template_description),
        ] {
            settings.bind(key, &**row, "text").build();
        }
        for (key, row) in [
            ("eject-after-import", &imp.eject_row),
            ("delete-after-upload", &imp.after_upload_row),
            ("auto-import", &imp.auto_import_row),
            ("notify", &imp.notify_row),
        ] {
            settings.bind(key, &**row, "active").build();
        }
        dialog.follow_server();
        dialog.setup_patterns();
        dialog.setup_immich();
        dialog
    }

    fn settings(&self) -> &gio::Settings {
        self.imp().settings.get().expect("given when it is made")
    }

    /// “Delete Only After the Upload” needs a server; one that is gone can
    /// be turned off still.
    fn follow_server(&self) {
        for key in ["immich-server", "delete-after-upload"] {
            self.settings().connect_changed(
                Some(key),
                glib::clone!(
                    #[weak(rename_to = dialog)]
                    self,
                    move |_, _| dialog.show_after_upload()
                ),
            );
        }
        self.show_after_upload();
    }

    fn show_after_upload(&self) {
        let settings = self.settings();
        let server = !settings.string("immich-server").is_empty();
        let row = &self.imp().after_upload_row;
        row.set_sensitive(server || settings.boolean("delete-after-upload"));
        row.set_subtitle(&if server {
            gettext("Deleting from the card waits for the upload")
        } else {
            gettext("Needs a connection to Immich")
        });
    }

    /// A row for each of `cameras` and of those with a corrected clock, by
    /// name, with what its clock is corrected by (D79); without any the
    /// group is not there.
    pub(crate) fn show_cameras(&self, cameras: BTreeSet<String>) {
        let imp = self.imp();
        for row in imp.clock_rows.take() {
            imp.clocks_group.remove(&row);
        }
        let shifts = Shifts::of_settings(self.settings());
        let mut cameras = cameras;
        cameras.extend(shifts.cameras().cloned());
        let mut rows = Vec::new();
        for camera in cameras {
            let row = adw::EntryRow::builder()
                // A model may have the marks of markup in it.
                .title(glib::markup_escape_text(&title_of(&camera)))
                .text(clock_shift::text(shifts.of(&camera)))
                .build();
            row.connect_changed(glib::clone!(
                #[weak(rename_to = dialog)]
                self,
                move |row| dialog.read_shift(row, &camera)
            ));
            imp.clocks_group.add(&row);
            rows.push(row);
        }
        imp.clocks_group.set_visible(!rows.is_empty());
        imp.clock_rows.replace(rows);
    }

    /// The shift in the field of `camera`, marked when it is none; one that
    /// can be read is saved, and the last such stays.
    fn read_shift(&self, row: &adw::EntryRow, camera: &str) {
        let Some(by) = clock_shift::parse(&row.text()) else {
            row.add_css_class("error");
            return;
        };
        row.remove_css_class("error");
        let mut shifts = Shifts::of_settings(self.settings());
        if shifts.of(camera) != by {
            shifts.set(camera, by);
            shifts.save(self.settings());
        }
    }

    fn setup_patterns(&self) {
        let imp = self.imp();
        let settings = self.settings();
        for (row, key) in [
            (&imp.pattern_row, "path-pattern"),
            (&imp.video_pattern_row, "video-pattern"),
        ] {
            row.set_text(&settings.string(key));
            row.connect_changed(glib::clone!(
                #[weak(rename_to = dialog)]
                self,
                move |_| dialog.update_previews()
            ));
        }
        for row in [&imp.next_number, &imp.counter_digits] {
            row.connect_value_notify(glib::clone!(
                #[weak(rename_to = dialog)]
                self,
                move |_| dialog.update_previews()
            ));
        }
        imp.save_pattern_row.connect_activated(glib::clone!(
            #[weak(rename_to = dialog)]
            self,
            move |_| dialog.ask_pattern_name()
        ));
        self.show_patterns();
        self.update_previews();
    }

    /// Saves the patterns that can work, and shows an example of the path
    /// each gives.
    fn update_previews(&self) {
        let imp = self.imp();
        let number = imp.next_number.value() as u64;
        let digits = imp.counter_digits.value() as usize;
        let show = |row: &adw::EntryRow, key: &str, preview: &PathPreview, kind: Kind| {
            let path: Result<String, PatternError> = read_pattern(row, self.settings(), key)
                .map(|p| preview_path(&p, &example(kind), &example_session(), number, digits));
            preview.show(&path);
        };
        let photos = &imp.pattern_row;
        show(photos, "path-pattern", &imp.preview_row, Kind::Photo);
        let videos = &imp.video_pattern_row;
        show(videos, "video-pattern", &imp.video_preview_row, Kind::Video);
    }

    fn save_patterns(&self, patterns: &[(String, String)]) {
        if let Err(e) = self.settings().set("patterns", patterns) {
            glib::g_warning!("harvest", "cannot save the patterns: {e}");
        }
        self.show_patterns();
    }

    /// A row for each saved pattern: a click makes it the pattern of the
    /// photos.
    fn show_patterns(&self) {
        let imp = self.imp();
        for row in imp.pattern_rows.take() {
            imp.patterns_group.remove(&row);
        }
        // Under them the row that adds one.
        imp.patterns_group.remove(&*imp.save_pattern_row);
        let mut rows = Vec::new();
        let saved = saved_patterns(self.settings());
        for (index, (name, pattern)) in saved.into_iter().enumerate() {
            let remove = gtk::Button::builder()
                .icon_name("user-trash-symbolic")
                .tooltip_text(gettext("Remove"))
                .valign(gtk::Align::Center)
                .css_classes(["flat"])
                .build();
            remove.connect_clicked(glib::clone!(
                #[weak(rename_to = dialog)]
                self,
                move |_| dialog.remove_pattern(index)
            ));
            let row = adw::ActionRow::builder()
                .title(glib::markup_escape_text(&name))
                .subtitle(format!("<tt>{}</tt>", glib::markup_escape_text(&pattern)))
                .activatable(true)
                .build();
            row.add_suffix(&remove);
            row.connect_activated(glib::clone!(
                #[weak(rename_to = dialog)]
                self,
                move |_| dialog.imp().pattern_row.set_text(&pattern)
            ));
            imp.patterns_group.add(&row);
            rows.push(row);
        }
        imp.patterns_group.add(&*imp.save_pattern_row);
        imp.pattern_rows.replace(rows);
    }

    fn remove_pattern(&self, index: usize) {
        let mut patterns = saved_patterns(self.settings());
        if index < patterns.len() {
            patterns.remove(index);
            self.save_patterns(&patterns);
        }
    }

    /// Asks for the name of the pattern of the photos, to save it.
    fn ask_pattern_name(&self) {
        let pattern = self.settings().string("path-pattern").to_string();
        let name = adw::EntryRow::builder().title(gettext("Name")).build();
        let list = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .css_classes(["boxed-list"])
            .build();
        list.append(&name);
        let dialog = adw::AlertDialog::new(Some(&gettext("Save Pattern")), Some(&pattern));
        dialog.set_extra_child(Some(&list));
        dialog.add_response("cancel", &gettext("_Cancel"));
        dialog.add_response("save", &gettext("_Save"));
        dialog.set_response_appearance("save", adw::ResponseAppearance::Suggested);
        dialog.set_response_enabled("save", false);
        dialog.set_default_response(Some("save"));
        dialog.set_close_response("cancel");
        name.connect_changed(glib::clone!(
            #[weak]
            dialog,
            move |name| dialog.set_response_enabled("save", !name.text().trim().is_empty())
        ));
        name.set_activates_default(true);
        dialog.connect_response(
            Some("save"),
            glib::clone!(
                #[weak(rename_to = preferences)]
                self,
                move |_, _| {
                    let mut patterns = saved_patterns(preferences.settings());
                    put_pattern(&mut patterns, name.text().trim(), &pattern);
                    preferences.save_patterns(&patterns);
                }
            ),
        );
        dialog.present(Some(self));
    }

    /// Shows where the copies go: “~/Pictures · 718 GB free”.
    pub(crate) fn show_destination(&self, folder: &str) {
        self.imp()
            .folder_row
            .set_subtitle(&glib::markup_escape_text(folder));
    }

    /// Shows the number the counter gives next, and warns when it and
    /// those after it may have been used: the numbers below `given` were
    /// given once (D67).
    pub(crate) fn show_next_number(&self, next: u64, given: u64) {
        let row = &self.imp().next_number;
        // A number above the most that can be set stays as it is.
        let most = row.adjustment().upper();
        row.adjustment().set_upper(most.max(next as f64));
        row.set_value(next as f64);
        row.set_subtitle(&used_text(next, given).unwrap_or_default());
        if next < given {
            row.add_css_class("warning");
        } else {
            row.remove_css_class("warning");
        }
    }
}

/// “Shift for DC-S5M2”: the title of the field of a camera.
fn title_of(camera: &str) -> String {
    // Translators: the field of what the clock of a camera is corrected by;
    // {model} is its model.
    gettext("Shift for {model}").replace("{model}", camera)
}

/// Saves `pattern` as `name`: in place of the one of that name, or last.
fn put_pattern(patterns: &mut Vec<(String, String)>, name: &str, pattern: &str) {
    match patterns.iter_mut().find(|(n, _)| n == name) {
        Some((_, old)) => pattern.clone_into(old),
        None => patterns.push((name.to_owned(), pattern.to_owned())),
    }
}

/// “Numbers from 412 on may have been used”, of a counter set lower.
fn used_text(next: u64, given: u64) -> Option<String> {
    (next < given).then(|| {
        // Translators: under the next number of the counter; {n} is it.
        gettext("Numbers from {n} on may have been used").replace("{n}", &next.to_string())
    })
}

/// A file for the example of a path.
fn example(kind: Kind) -> MediaFile {
    let name = match kind {
        Kind::Video => "P1021395.MP4",
        Kind::Photo | Kind::Raw => "P1021394.JPG",
    };
    MediaFile {
        path: name.into(),
        name: name.to_owned(),
        kind,
        size: 0,
        mtime_ns: 0,
        taken: LocalTime::from_exif("2026:10:25 09:05:12", None)
            .map(|time| Taken::new(time, DateSource::Exif)),
        camera: Some("DC-S5M2".to_owned()),
        duration: None,
        key: None,
        on_disk: OnDisk::New,
    }
}

/// The name of a session in the example of a path.
fn example_session() -> String {
    // Translators: in the example of a path, where the name of a session
    // goes.
    gettext("Session name")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pattern_saved_under_a_name_in_use_takes_its_place() {
        let mut patterns = Vec::new();
        put_pattern(&mut patterns, "Trips", "{date}{ext}");
        put_pattern(&mut patterns, "Family", "{name}{ext}");
        put_pattern(&mut patterns, "Trips", "{YYYY}/{name}{ext}");
        let saved: Vec<(&str, &str)> = patterns
            .iter()
            .map(|(name, pattern)| (name.as_str(), pattern.as_str()))
            .collect();
        assert_eq!(
            saved,
            [("Trips", "{YYYY}/{name}{ext}"), ("Family", "{name}{ext}")]
        );
    }

    #[test]
    fn a_counter_set_lower_warns_of_the_numbers_used() {
        assert_eq!(used_text(500, 500), None);
        assert_eq!(used_text(600, 500), None);
        assert_eq!(
            used_text(412, 500).as_deref(),
            Some("Numbers from 412 on may have been used")
        );
    }
}
