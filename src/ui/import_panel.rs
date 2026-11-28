// SPDX-License-Identifier: GPL-3.0-or-later

//! The import panel (PLAN.md 5; docs/makiety/README.md, 02): where the
//! selected files go and under what names, with the path of one of them as
//! the pattern gives it. The pattern stays in the settings while it is
//! valid.

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::HashMap;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::{gettext, ngettext};
use gtk::{gio, glib};

use crate::config;
use crate::import::{space_needed, target_path};
use crate::pattern::{self, COUNTER_DIGITS, Pattern, PatternError};
use crate::scan::{Kind, MediaFile};
use crate::sidecar::Template;

/// The name of the toggle for a pattern that is not a preset.
const CUSTOM: &str = "custom";

/// The speed an import is estimated at, in bytes a second, until earlier
/// imports say better: a card in a slow reader. It is never shown.
pub const ASSUMED_SPEED: u64 = 40_000_000;

/// The number `{counter}` shows in the preview.
const PREVIEW_COUNTER: u64 = 1;

/// A session with selected shots.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionFacts {
    /// What tells it apart from the other sessions: the path of its first
    /// file, which stays over a refresh.
    pub key: String,
    /// “Oct 25, 09:10–10:05”.
    pub title: String,
}

/// What the panel shows of the selection.
#[derive(Clone, Debug)]
pub struct Facts {
    pub files: usize,
    pub size: u64,
    /// The free space on the disk of the destination, once read.
    pub free: Option<u64>,
    /// The destination folder, as people see it.
    pub folder: String,
    pub sessions: Vec<SessionFacts>,
    /// The first selected file and the key of its session.
    pub sample: Option<(MediaFile, String)>,
    /// How fast earlier imports went, in bytes a second.
    pub speed: Option<u64>,
    /// The selected files of 0 bytes.
    pub empty_files: Vec<String>,
    /// The session names used lately, the latest first.
    pub recent_names: Vec<String>,
}

/// The row of a session: its day and hours, and a field for its name.
#[derive(Clone, Debug)]
pub struct SessionRow {
    pub key: String,
    pub row: adw::PreferencesRow,
    pub entry: gtk::Entry,
}

mod imp {
    use super::*;

    #[derive(Default, gtk::CompositeTemplate)]
    #[template(resource = "/me/bojanowski/Harvest/ui/import-panel.ui")]
    pub struct ImportPanel {
        #[template_child]
        pub title: TemplateChild<adw::WindowTitle>,
        #[template_child]
        pub empty_banner: TemplateChild<adw::Banner>,
        #[template_child]
        pub folder_row: TemplateChild<adw::ActionRow>,
        #[template_child]
        pub presets: TemplateChild<adw::ToggleGroup>,
        #[template_child]
        pub pattern_row: TemplateChild<adw::EntryRow>,
        #[template_child]
        pub preview_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub tokens_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub sessions_group: TemplateChild<adw::PreferencesGroup>,
        #[template_child]
        pub template_row: TemplateChild<adw::ExpanderRow>,
        #[template_child]
        pub template_author: TemplateChild<adw::EntryRow>,
        #[template_child]
        pub template_rights: TemplateChild<adw::EntryRow>,
        #[template_child]
        pub template_keywords: TemplateChild<adw::EntryRow>,
        #[template_child]
        pub template_place: TemplateChild<adw::EntryRow>,
        #[template_child]
        pub template_description: TemplateChild<adw::EntryRow>,
        #[template_child]
        pub estimate_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub estimate_note: TemplateChild<gtk::Label>,
        #[template_child]
        pub start_button: TemplateChild<gtk::Button>,
        pub settings: OnceCell<gio::Settings>,
        pub facts: RefCell<Option<Facts>>,
        /// The pattern in the field, when it is valid.
        pub pattern: RefCell<Option<Pattern>>,
        /// The rows of the sessions, with their keys.
        pub session_rows: RefCell<Vec<SessionRow>>,
        /// The names given to sessions, by their keys.
        pub session_names: RefCell<HashMap<String, String>>,
        /// The row with the recent session names, under the sessions.
        pub recent_row: OnceCell<adw::PreferencesRow>,
        pub recent_box: OnceCell<adw::WrapBox>,
        /// The names on it, and whether it is in the group now.
        pub recent_names: RefCell<Vec<String>>,
        pub recent_shown: Cell<bool>,
        /// The field and the toggles are being set from each other.
        pub syncing: Cell<bool>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for ImportPanel {
        const NAME: &'static str = "ImportPanel";
        type Type = super::ImportPanel;
        type ParentType = adw::Bin;

        fn class_init(klass: &mut Self::Class) {
            klass.bind_template();
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for ImportPanel {
        fn constructed(&self) {
            self.parent_constructed();
            self.obj().setup();
        }
    }

    impl WidgetImpl for ImportPanel {}
    impl BinImpl for ImportPanel {}
}

glib::wrapper! {
    pub struct ImportPanel(ObjectSubclass<imp::ImportPanel>)
        @extends adw::Bin, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl ImportPanel {
    pub fn new() -> Self {
        glib::Object::new()
    }

    fn settings(&self) -> &gio::Settings {
        self.imp()
            .settings
            .get_or_init(|| gio::Settings::new(config::BASE_ID))
    }

    fn setup(&self) {
        let imp = self.imp();
        imp.pattern_row.connect_changed(glib::clone!(
            #[weak(rename_to = panel)]
            self,
            move |_| {
                if !panel.imp().syncing.get() {
                    panel.pattern_changed();
                }
            }
        ));
        imp.presets.connect_active_name_notify(glib::clone!(
            #[weak(rename_to = panel)]
            self,
            move |_| panel.preset_chosen()
        ));
        // Translators: a link under the pattern of a path.
        let link = glib::markup_escape_text(&gettext("list of tokens"));
        imp.tokens_label
            .set_markup(&format!("<a href=\"tokens\">{link}</a>"));
        imp.tokens_label.connect_activate_link(glib::clone!(
            #[weak(rename_to = panel)]
            self,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |_, _| {
                if let Err(e) = panel.activate_action("win.pattern-tokens", None) {
                    glib::g_warning!("harvest", "cannot show the tokens: {e}");
                }
                glib::Propagation::Stop
            }
        ));
        let settings = self.settings();
        settings
            .bind("template-enabled", &*imp.template_row, "enable-expansion")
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
        let saved = self.settings().string("path-pattern");
        imp.pattern_row.set_text(&saved);
        // An empty field gives no signal.
        self.pattern_changed();
    }

    /// Shows `facts`, the selection as it is now.
    pub fn show_facts(&self, facts: Facts) {
        let imp = self.imp();
        imp.title.set_title(&title_text(facts.files));
        imp.title
            .set_subtitle(glib::format_size(facts.size).as_ref());
        imp.folder_row
            .set_subtitle(&folder_text(&facts.folder, facts.free, facts.size));
        let estimate = estimate_text(facts.size, facts.speed);
        imp.estimate_label.set_label(&estimate);
        imp.estimate_note.set_label(&estimate);
        // Hidden, not only folded: a screen reader would read its text.
        let warn = !facts.empty_files.is_empty();
        imp.empty_banner.set_visible(warn);
        imp.empty_banner.set_revealed(warn);
        if warn {
            imp.empty_banner.set_title(&empty_text(&facts.empty_files));
        }
        self.show_sessions(&facts.sessions);
        self.show_recent(&facts.recent_names);
        imp.facts.replace(Some(facts));
        self.update_preview();
    }

    /// A row for each session, kept while the sessions stay the same.
    fn show_sessions(&self, sessions: &[SessionFacts]) {
        let imp = self.imp();
        let same = {
            let rows = imp.session_rows.borrow();
            rows.len() == sessions.len()
                && rows
                    .iter()
                    .zip(sessions)
                    .all(|(r, s)| r.key == s.key && r.row.title() == s.title)
        };
        if same {
            return;
        }
        for row in imp.session_rows.take() {
            imp.sessions_group.remove(&row.row);
        }
        let mut rows = Vec::with_capacity(sessions.len());
        for session in sessions {
            let row = session_row(session);
            if let Some(name) = imp.session_names.borrow().get(&session.key) {
                row.entry.set_text(name);
            }
            let key = session.key.clone();
            row.entry.connect_changed(glib::clone!(
                #[weak(rename_to = panel)]
                self,
                move |entry| {
                    panel
                        .imp()
                        .session_names
                        .borrow_mut()
                        .insert(key.clone(), entry.text().to_string());
                    panel.update_preview();
                }
            ));
            imp.sessions_group.add(&row.row);
            rows.push(row);
        }
        imp.session_rows.replace(rows);
        self.update_name_hints();
    }

    /// The session names used lately, as buttons under the sessions.
    fn show_recent(&self, names: &[String]) {
        let imp = self.imp();
        let (row, list) = self.recent_widgets();
        // After the rows of the sessions, which may have been made again.
        if imp.recent_shown.replace(false) {
            imp.sessions_group.remove(row);
        }
        if *imp.recent_names.borrow() != names {
            while let Some(child) = list.first_child().and_then(|c| c.next_sibling()) {
                list.remove(&child);
            }
            for name in names {
                list.append(&self.recent_button(name));
            }
            imp.recent_names.replace(names.to_vec());
        }
        if !names.is_empty() {
            imp.sessions_group.add(row);
            imp.recent_shown.set(true);
        }
    }

    fn recent_widgets(&self) -> (&adw::PreferencesRow, &adw::WrapBox) {
        let imp = self.imp();
        let list = imp.recent_box.get_or_init(|| {
            let list = adw::WrapBox::builder()
                .child_spacing(6)
                .line_spacing(6)
                .margin_top(9)
                .margin_bottom(9)
                .margin_start(12)
                .margin_end(12)
                .build();
            // Translators: before the session names used lately.
            let title = gtk::Label::builder()
                .label(gettext("Recent:"))
                .valign(gtk::Align::Center)
                .css_classes(["caption", "dimmed"])
                .build();
            list.append(&title);
            list
        });
        let row = imp.recent_row.get_or_init(|| {
            adw::PreferencesRow::builder()
                .title(gettext("Recent:"))
                .activatable(false)
                .focusable(false)
                .child(list)
                .build()
        });
        (row, list)
    }

    fn recent_button(&self, name: &str) -> gtk::Button {
        let label = gtk::Label::builder()
            .label(name)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .max_width_chars(24)
            .css_classes(["caption"])
            .build();
        let button = gtk::Button::builder()
            .child(&label)
            .tooltip_text(gettext("Use This Name"))
            .build();
        let name = name.to_owned();
        button.connect_clicked(glib::clone!(
            #[weak(rename_to = panel)]
            self,
            move |_| panel.use_name(&name)
        ));
        button
    }

    /// Puts `name` into the first session without one, or the last.
    fn use_name(&self, name: &str) {
        let entry = {
            let rows = self.imp().session_rows.borrow();
            rows.iter()
                .find(|r| r.entry.text().trim().is_empty())
                .or(rows.last())
                .map(|r| r.entry.clone())
        };
        if let Some(entry) = entry {
            entry.set_text(name);
        }
    }

    /// The template to write, when it is on and says anything.
    pub fn template(&self) -> Option<Template> {
        let imp = self.imp();
        let text = |row: &adw::EntryRow| row.text().to_string();
        let template = Template {
            author: text(&imp.template_author),
            rights: text(&imp.template_rights),
            keywords: text(&imp.template_keywords),
            place: text(&imp.template_place),
            description: text(&imp.template_description),
        };
        (imp.template_row.enables_expansion() && !template.is_empty()).then_some(template)
    }

    /// The buttons of the recent names (debug builds, for the tour).
    #[cfg(debug_assertions)]
    pub fn recent_list(&self) -> Option<adw::WrapBox> {
        self.imp().recent_box.get().cloned()
    }

    /// A name is optional unless the pattern needs it (PLAN.md 4.3).
    fn update_name_hints(&self) {
        let imp = self.imp();
        let needed = imp
            .pattern
            .borrow()
            .as_ref()
            .is_some_and(Pattern::uses_session);
        let hint = if needed {
            // Translators: the empty field of a session name, when the
            // pattern of the path has {session}.
            gettext("Name (required by this pattern)")
        } else {
            // Translators: the empty field of a session name.
            gettext("Name (optional)")
        };
        for row in imp.session_rows.borrow().iter() {
            row.entry.set_placeholder_text(Some(&hint));
        }
    }

    fn pattern_changed(&self) {
        let imp = self.imp();
        let text = imp.pattern_row.text();
        let parsed = Pattern::parse(&text);
        if parsed.is_ok() {
            imp.pattern_row.remove_css_class("error");
            if self.settings().string("path-pattern") != text
                && let Err(e) = self.settings().set_string("path-pattern", &text)
            {
                glib::g_warning!("harvest", "cannot save the pattern: {e}");
            }
        } else {
            imp.pattern_row.add_css_class("error");
        }
        imp.pattern.replace(parsed.ok());

        imp.syncing.set(true);
        imp.presets.set_active_name(Some(preset_of(&text)));
        imp.syncing.set(false);
        self.update_name_hints();
        self.update_preview();
    }

    fn preset_chosen(&self) {
        let imp = self.imp();
        if imp.syncing.get() {
            return;
        }
        let name = imp.presets.active_name();
        match pattern::PRESETS
            .iter()
            .find(|p| Some(p.id) == name.as_deref())
        {
            Some(preset) => {
                // Setting a text empties the field first: one change.
                imp.syncing.set(true);
                imp.pattern_row.set_text(preset.pattern);
                imp.syncing.set(false);
                self.pattern_changed();
            }
            None => {
                imp.pattern_row.grab_focus();
            }
        }
    }

    fn update_preview(&self) {
        let imp = self.imp();
        let facts = imp.facts.borrow();
        let text = match Pattern::parse(&imp.pattern_row.text()) {
            Err(e) => glib::markup_escape_text(&error_text(&e)).to_string(),
            Ok(pattern) => {
                let path = facts
                    .as_ref()
                    .and_then(|f| f.sample.as_ref())
                    .map(|(file, key)| {
                        let names = imp.session_names.borrow();
                        let session = names.get(key).map_or("", String::as_str);
                        preview_path(&pattern, file, session)
                    });
                preview_markup(path.as_deref().unwrap_or(""))
            }
        };
        imp.preview_label.set_markup(&text);
        drop(facts);
        self.update_start();
    }

    /// The pattern in the field.
    pub fn pattern_text(&self) -> String {
        self.imp().pattern_row.text().to_string()
    }

    /// The name given to the session `key`.
    pub fn session_name(&self, key: &str) -> String {
        self.imp()
            .session_names
            .borrow()
            .get(key)
            .map_or_else(String::new, |name| name.trim().to_owned())
    }

    /// The import can start: a valid pattern, a name for each session if
    /// it needs them, and room on the disk when that is known.
    fn update_start(&self) {
        let imp = self.imp();
        let facts = imp.facts.borrow();
        let pattern = imp.pattern.borrow();
        let ready = facts.as_ref().is_some_and(|facts| {
            let names = imp.session_names.borrow();
            let named = |s: &SessionFacts| names.get(&s.key).is_some_and(|n| !n.trim().is_empty());
            facts.files > 0
                && facts
                    .free
                    .is_none_or(|free| free >= space_needed(facts.size))
                && pattern
                    .as_ref()
                    .is_some_and(|p| !p.uses_session() || facts.sessions.iter().all(named))
        });
        imp.start_button.set_sensitive(ready);
    }

    /// The path in the preview now (debug builds, for the tour).
    #[cfg(debug_assertions)]
    pub fn preview_text(&self) -> String {
        self.imp().preview_label.text().to_string()
    }

    /// The pattern in the field is valid (debug builds, for the tour).
    #[cfg(debug_assertions)]
    pub fn pattern_is_valid(&self) -> bool {
        self.imp().pattern.borrow().is_some() && !self.imp().pattern_row.has_css_class("error")
    }
}

/// A row with the day and hours of `session` above an empty field. The
/// field is named after them for a screen reader.
fn session_row(session: &SessionFacts) -> SessionRow {
    let title = gtk::Label::builder()
        .label(&session.title)
        .xalign(0.0)
        .wrap(true)
        .build();
    let entry = gtk::Entry::builder().hexpand(true).build();
    entry.update_relation(&[gtk::accessible::Relation::LabelledBy(&[title.upcast_ref()])]);
    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(6)
        .margin_top(9)
        .margin_bottom(9)
        .margin_start(12)
        .margin_end(12)
        .build();
    content.append(&title);
    content.append(&entry);
    let row = adw::PreferencesRow::builder()
        .title(&session.title)
        .activatable(false)
        .focusable(false)
        .child(&content)
        .build();
    SessionRow {
        key: session.key.clone(),
        row,
        entry,
    }
}

/// The toggle of the pattern `text`.
fn preset_of(text: &str) -> &'static str {
    pattern::PRESETS
        .iter()
        .find(|p| p.pattern == text)
        .map_or(CUSTOM, |p| p.id)
}

/// The path `pattern` gives `file` in a session named `session`.
fn preview_path(pattern: &Pattern, file: &MediaFile, session: &str) -> String {
    let kind = match file.kind {
        Kind::Photo | Kind::Raw => {
            // Translators: a folder for photos, the value of {type} in a
            // pattern of a path.
            gettext("Photos")
        }
        // Translators: a folder for videos, the value of {type} in a
        // pattern of a path.
        Kind::Video => gettext("Videos"),
    };
    target_path(
        pattern,
        file,
        session,
        PREVIEW_COUNTER,
        COUNTER_DIGITS,
        &kind,
    )
    .to_string_lossy()
    .into_owned()
}

/// “Preview: 2026/2026-10-25/P1021394.JPG”, the path in monospace.
fn preview_markup(path: &str) -> String {
    let path = format!("<tt>{}</tt>", glib::markup_escape_text(path));
    // Translators: under the pattern of a path; {path} is an example of
    // the path it gives.
    gettext("Preview: {path}").replace("{path}", &path)
}

/// “1 file has 0 bytes (P1021402.JPG). …”, with the names as markup.
fn empty_text(names: &[String]) -> String {
    let count = u32::try_from(names.len()).unwrap_or(u32::MAX);
    let list = glib::markup_escape_text(&names.join(", "));
    ngettext(
        "{n} file has 0 bytes ({files}). This is usually a sign of a damaged card: it will not be copied.",
        "{n} files have 0 bytes ({files}). This is usually a sign of a damaged card: they will not be copied.",
        count,
    )
    .replace("{n}", &names.len().to_string())
    .replace("{files}", &list)
}

/// “Import of 141 files”, the title of the panel.
fn title_text(files: usize) -> String {
    let count = u32::try_from(files).unwrap_or(u32::MAX);
    // Translators: the title of the import panel, a noun phrase (in Polish
    // “Import 141 plików”).
    ngettext("Import of {n} File", "Import of {n} Files", count).replace("{n}", &files.to_string())
}

/// “~/Pictures · 718 GB free, enough”, under the title of the folder.
fn folder_text(folder: &str, free: Option<u64>, size: u64) -> String {
    let folder = glib::markup_escape_text(folder);
    match free {
        Some(free) => format!("{folder} · {}", space_text(free, size)),
        None => folder.to_string(),
    }
}

fn space_text(free: u64, size: u64) -> String {
    let needed = space_needed(size);
    let enough = free >= needed;
    let free = glib::format_size(free);
    if enough {
        // Translators: the free space on the disk of the destination folder.
        gettext("{free} free, enough").replace("{free}", &free)
    } else {
        // Translators: the free space on the disk of the destination
        // folder, and the space the import needs with a margin.
        gettext("{free} free, {needed} needed")
            .replace("{free}", &free)
            .replace("{needed}", &glib::format_size(needed))
    }
}

/// “Estimated time: 3 min”, at the speed of earlier imports or, without
/// them, at a cautious one.
fn estimate_text(size: u64, speed: Option<u64>) -> String {
    let speed = speed.filter(|s| *s > 0).unwrap_or(ASSUMED_SPEED);
    let seconds = size.div_ceil(speed);
    let time = if seconds < 60 {
        // Translators: how long an import takes, after “Estimated time:”.
        gettext("under a minute")
    } else {
        let minutes = seconds.div_ceil(60);
        if minutes < 60 {
            // Translators: how long an import takes, in minutes.
            gettext("{minutes} min").replace("{minutes}", &minutes.to_string())
        } else {
            // Translators: how long an import takes, in hours and minutes.
            gettext("{hours} h {minutes} min")
                .replace("{hours}", &(minutes / 60).to_string())
                .replace("{minutes}", &(minutes % 60).to_string())
        }
    };
    // Translators: in the bar of the import panel.
    gettext("Estimated time: {time}").replace("{time}", &time)
}

/// What is wrong with a pattern.
pub fn error_text(error: &PatternError) -> String {
    match error {
        PatternError::Empty => gettext("Enter a pattern"),
        PatternError::UnknownToken(name) => {
            // Translators: {token} is what was typed between the braces.
            gettext("There is no token {token}").replace("{token}", &format!("{{{name}}}"))
        }
        PatternError::UnclosedBrace => gettext("A “{” has no closing “}”"),
        PatternError::StrayBrace => gettext("A “}” has no opening “{”"),
        PatternError::OutsideDestination => {
            gettext("The path must stay inside the destination folder")
        }
        PatternError::NoFileName => gettext("The pattern must end with a file name"),
        // Translators: {ext} is a token of the pattern, keep it as it is.
        PatternError::NoExtension => gettext("The file name must have {ext}"),
    }
}

/// The tokens of a pattern with what each stands for, as the body of a
/// dialog.
pub fn tokens_markup() -> String {
    [
        // Translators: what a token of a path pattern stands for.
        ("{YYYY}", gettext("year")),
        // Translators: what a token of a path pattern stands for.
        ("{YY}", gettext("year, two digits")),
        // Translators: what a token of a path pattern stands for.
        ("{MM}", gettext("month")),
        // Translators: what a token of a path pattern stands for.
        ("{DD}", gettext("day")),
        // Translators: what a token of a path pattern stands for.
        ("{HH}", gettext("hour")),
        // Translators: what a token of a path pattern stands for.
        ("{mm}", gettext("minute")),
        // Translators: what a token of a path pattern stands for.
        ("{ss}", gettext("second")),
        // Translators: what a token of a path pattern stands for.
        ("{date}", gettext("date, as 2026-10-25")),
        // Translators: what a token of a path pattern stands for.
        ("{session}", gettext("name of the session")),
        // Translators: what a token of a path pattern stands for.
        ("{camera}", gettext("camera model")),
        // Translators: what a token of a path pattern stands for.
        ("{name}", gettext("original name, without the extension")),
        // Translators: what a token of a path pattern stands for.
        ("{ext}", gettext("original extension")),
        // Translators: what a token of a path pattern stands for.
        (
            "{counter}",
            gettext("counter that continues between imports"),
        ),
        // Translators: what a token of a path pattern stands for.
        ("{type}", gettext("Photos or Videos")),
    ]
    .iter()
    .map(|(token, what)| format!("<tt>{token}</tt> {}", glib::markup_escape_text(what)))
    .collect::<Vec<_>>()
    .join("\n")
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::dates::LocalTime;
    use crate::on_disk::OnDisk;
    use crate::scan::{DateSource, Taken};

    fn file() -> MediaFile {
        MediaFile {
            path: PathBuf::from("/card/DCIM/100TEST/P1021394.JPG"),
            name: "100TEST/P1021394.JPG".to_owned(),
            kind: Kind::Photo,
            size: 1,
            mtime_ns: 0,
            taken: Some(Taken {
                time: LocalTime::from_exif("2026:10:25 09:05:12", None).unwrap(),
                source: DateSource::Exif,
            }),
            camera: Some("DC-S5M2".to_owned()),
            duration: None,
            key: None,
            on_disk: OnDisk::New,
        }
    }

    #[test]
    fn the_preview_is_the_path_of_a_selected_file() {
        let path = |text: &str, session: &str| {
            preview_path(&Pattern::parse(text).unwrap(), &file(), session)
        };
        assert_eq!(path(pattern::DEFAULT, ""), "2026/2026-10-25/P1021394.JPG");
        assert_eq!(
            path("{YYYY}/{date} {session}/{name}{ext}", "Hel"),
            "2026/2026-10-25 Hel/P1021394.JPG"
        );
        assert_eq!(
            path("{camera}/{type}/{counter}{ext}", ""),
            "DC-S5M2/Photos/0001.JPG"
        );
    }

    #[test]
    fn the_free_space_says_whether_the_import_fits() {
        assert_eq!(folder_text("~/a&b", None, 1), "~/a&amp;b");
        assert_eq!(
            folder_text("~/Pictures", Some(1_100_000_000), 1_000_000_000),
            "~/Pictures · 1.1\u{a0}GB free, enough"
        );
        // One byte short of the size and the margin.
        assert_eq!(
            space_text(1_099_999_999, 1_000_000_000),
            "1.1\u{a0}GB free, 1.1\u{a0}GB needed"
        );
    }

    #[test]
    fn the_estimate_reads_in_minutes_and_hours() {
        let measured = Some(95_000_000);
        assert_eq!(
            estimate_text(1_000, measured),
            "Estimated time: under a minute"
        );
        assert_eq!(
            estimate_text(16_100_000_000, measured),
            "Estimated time: 3 min"
        );
        assert_eq!(
            estimate_text(950_000_000_000, measured),
            "Estimated time: 2 h 47 min"
        );
        // Without earlier imports: a cautious 40 MB/s.
        assert_eq!(estimate_text(16_100_000_000, None), "Estimated time: 7 min");
        assert_eq!(
            estimate_text(16_100_000_000, Some(0)),
            "Estimated time: 7 min"
        );
    }

    #[test]
    fn a_pattern_is_a_preset_or_custom() {
        assert_eq!(preset_of(pattern::DEFAULT), "date");
        assert_eq!(preset_of(pattern::PRESETS[1].pattern), "session");
        assert_eq!(preset_of(pattern::PRESETS[2].pattern), "counter");
        assert_eq!(preset_of("{name}{ext}"), CUSTOM);
    }
}
