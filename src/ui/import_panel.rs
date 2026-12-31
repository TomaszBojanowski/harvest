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
use crate::dates::LocalTime;
use crate::immich::Address;
use crate::import::{Patterns, space_needed, target_path};
use crate::pattern::{self, Pattern, PatternError};
use crate::scan::{Kind, MediaFile};
use crate::session_names::{self, NameUsed};
use crate::sidecar::Template;
use crate::ui::count;
use crate::ui::path_preview::{PathPreview, read_pattern, saved_patterns};
use crate::ui::window::clock::day_of_name;

/// The name of the toggle for a pattern that is not a preset.
const CUSTOM: &str = "custom";

/// The speed an import is estimated at, in bytes a second, until earlier
/// imports say better: a card in a slow reader. It is never shown.
pub(super) const ASSUMED_SPEED: u64 = 40_000_000;

/// How many names used lately are offered for a session.
const OFFERED_NAMES: usize = 6;

/// The number `{counter}` shows in the preview.
const PREVIEW_COUNTER: u64 = 1;

/// A session with selected shots.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SessionFacts {
    /// What tells it apart from the other sessions: the path of its first
    /// file, which stays over a refresh.
    pub(crate) key: String,
    /// “Oct 25, 09:10–10:05”.
    pub(crate) title: String,
    /// When its first photo or video was taken, if that is known.
    pub(crate) day: Option<LocalTime>,
    /// It has selected photos, and selected videos.
    pub(crate) photos: bool,
    pub(crate) videos: bool,
}

/// What the panel shows of the selection.
#[derive(Clone, Debug)]
pub(crate) struct Facts {
    pub(crate) files: usize,
    pub(crate) size: u64,
    /// The free space on the disk of the destination, once read.
    pub(crate) free: Option<u64>,
    /// The destination folder, as people see it.
    pub(crate) folder: String,
    pub(crate) sessions: Vec<SessionFacts>,
    /// A selected file, for the preview of its path, and the key of its
    /// session.
    pub(crate) sample: Option<(MediaFile, String)>,
    /// How fast earlier imports went, in bytes a second.
    pub(crate) speed: Option<u64>,
    /// The selected files of 0 bytes.
    pub(crate) empty_files: Vec<String>,
    /// The selected files whose names are not in UTF-8.
    pub(crate) badly_named: Vec<String>,
    /// The session names used lately, the latest first.
    pub(crate) recent_names: Vec<NameUsed>,
    /// They are on a card, not in a folder.
    pub(crate) card: bool,
    /// They are the files of an iPhone.
    pub(crate) phone: bool,
}

/// The row of a session: its day and hours, and a field for its name.
#[derive(Clone, Debug)]
pub(crate) struct SessionRow {
    pub(crate) key: String,
    pub(crate) row: adw::PreferencesRow,
    pub(crate) entry: gtk::Entry,
}

mod imp {
    use super::*;

    #[derive(Default, gtk::CompositeTemplate)]
    #[template(resource = "/me/bojanowski/Harvest/ui/import-panel.ui")]
    pub(crate) struct ImportPanel {
        #[template_child]
        pub(crate) title: TemplateChild<adw::WindowTitle>,
        #[template_child]
        pub(crate) warning_banner: TemplateChild<adw::Banner>,
        #[template_child]
        pub(crate) folder_row: TemplateChild<adw::ActionRow>,
        #[template_child]
        pub(crate) presets: TemplateChild<adw::ToggleGroup>,
        #[template_child]
        pub(crate) saved_row: TemplateChild<adw::PreferencesRow>,
        #[template_child]
        pub(crate) saved_box: TemplateChild<adw::WrapBox>,
        #[template_child]
        pub(crate) pattern_row: TemplateChild<adw::EntryRow>,
        #[template_child]
        pub(crate) preview_row: TemplateChild<PathPreview>,
        #[template_child]
        pub(crate) sessions_group: TemplateChild<adw::PreferencesGroup>,
        #[template_child]
        pub(crate) template_row: TemplateChild<adw::SwitchRow>,
        #[template_child]
        pub(crate) after_group: TemplateChild<adw::PreferencesGroup>,
        #[template_child]
        pub(crate) upload_row: TemplateChild<adw::SwitchRow>,
        #[template_child]
        pub(crate) eject_row: TemplateChild<adw::SwitchRow>,
        #[template_child]
        pub(crate) estimate_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub(crate) estimate_note: TemplateChild<gtk::Label>,
        #[template_child]
        pub(crate) start_button: TemplateChild<gtk::Button>,
        pub(crate) settings: OnceCell<gio::Settings>,
        pub(crate) facts: RefCell<Option<Facts>>,
        /// The pattern in the field and that of the videos, when they can
        /// work.
        pub(crate) patterns: RefCell<Option<Patterns>>,
        /// The saved patterns, each with its button.
        pub(crate) saved: RefCell<Vec<(String, gtk::ToggleButton)>>,
        /// The rows of the sessions, with their keys.
        pub(crate) session_rows: RefCell<Vec<SessionRow>>,
        /// The names given to sessions, by their keys.
        pub(crate) session_names: RefCell<HashMap<String, String>>,
        /// The row with the recent session names, under the sessions.
        pub(crate) recent_row: OnceCell<adw::PreferencesRow>,
        pub(crate) recent_box: OnceCell<adw::WrapBox>,
        /// Its buttons, and whether it is in the group now.
        pub(crate) recent_buttons: RefCell<Vec<gtk::Button>>,
        pub(crate) recent_shown: Cell<bool>,
        /// The field and the toggles are set from each other.
        pub(crate) syncing: Cell<bool>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for ImportPanel {
        const NAME: &'static str = "ImportPanel";
        type Type = super::ImportPanel;
        type ParentType = adw::Bin;

        fn class_init(klass: &mut Self::Class) {
            PathPreview::ensure_type();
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
    pub(crate) struct ImportPanel(ObjectSubclass<imp::ImportPanel>)
        @extends adw::Bin, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl ImportPanel {
    pub(crate) fn new() -> Self {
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
        let settings = self.settings();
        settings
            .bind("template-enabled", &*imp.template_row, "active")
            .build();
        self.follow_settings();
        self.show_saved();
        self.reset_after();
        let saved = self.settings().string("path-pattern");
        imp.pattern_row.set_text(&saved);
        // An empty field gives no signal.
        self.pattern_changed();
    }

    /// The preferences change the patterns and the digits of the counter.
    fn follow_settings(&self) {
        self.settings().connect_changed(
            None,
            glib::clone!(
                #[weak(rename_to = panel)]
                self,
                move |settings, key| match key {
                    "path-pattern" => {
                        let saved = settings.string("path-pattern");
                        if panel.imp().pattern_row.text() != saved {
                            panel.set_pattern(&saved);
                        }
                    }
                    "patterns" => panel.show_saved(),
                    "immich-server" | "immich-auto" | "eject-after-import" => panel.reset_after(),
                    "video-pattern-enabled" | "video-pattern" | "counter-digits" => {
                        panel.pattern_changed();
                    }
                    _ => {}
                }
            ),
        );
    }

    /// What comes after the next import, as the preferences say: the server
    /// its files go to, without one there is no switch, and the card, which
    /// a folder is not.
    pub(crate) fn reset_after(&self) {
        let imp = self.imp();
        let settings = self.settings();
        let server = Address::parse(&settings.string("immich-server")).ok();
        imp.upload_row.set_visible(server.is_some());
        imp.upload_row
            .set_subtitle(server.as_ref().map_or("", Address::host));
        imp.upload_row.set_active(settings.boolean("immich-auto"));
        imp.eject_row
            .set_active(settings.boolean("eject-after-import"));
        self.show_after();
    }

    /// The switches of what comes after the import, when there are some.
    fn show_after(&self) {
        let imp = self.imp();
        let (card, phone) =
            (imp.facts.borrow().as_ref()).map_or((false, false), |facts| (facts.card, facts.phone));
        imp.eject_row.set_visible(card);
        let (title, subtitle) = if phone {
            (
                gettext("Eject iPhone"),
                // Translators: when an iPhone is ejected.
                gettext("After an import without errors or warnings."),
            )
        } else {
            (
                gettext("Eject the Card"),
                gettext(
                    // Translators: when the card is ejected; “Done” is a button.
                    "After an import without errors or warnings. If files can be deleted from the card, it is ejected after they are deleted or when you choose “Done”.",
                ),
            )
        };
        imp.eject_row.set_title(&title);
        imp.eject_row.set_subtitle(&subtitle);
        imp.after_group
            .set_visible(card || imp.upload_row.get_visible());
    }

    /// The files of the import are to be uploaded.
    pub(crate) fn uploads(&self) -> bool {
        let row = &self.imp().upload_row;
        row.get_visible() && row.is_active()
    }

    /// The card is to be ejected after the import.
    pub(crate) fn ejects(&self) -> bool {
        let row = &self.imp().eject_row;
        row.get_visible() && row.is_active()
    }

    /// A button for each saved pattern (D64).
    fn show_saved(&self) {
        let imp = self.imp();
        for (_, button) in imp.saved.take() {
            imp.saved_box.remove(&button);
        }
        let mut saved = Vec::new();
        for (name, pattern) in saved_patterns(self.settings()) {
            let label = gtk::Label::builder()
                .label(&name)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .max_width_chars(24)
                .css_classes(["caption"])
                .build();
            let button = gtk::ToggleButton::builder()
                .child(&label)
                .tooltip_text(&pattern)
                .build();
            let chosen = pattern.clone();
            button.connect_clicked(glib::clone!(
                #[weak(rename_to = panel)]
                self,
                move |_| panel.set_pattern(&chosen)
            ));
            imp.saved_box.append(&button);
            saved.push((pattern, button));
        }
        imp.saved_row.set_visible(!saved.is_empty());
        imp.saved.replace(saved);
        self.mark_saved();
    }

    /// Marks the saved pattern that is in the field.
    fn mark_saved(&self) {
        let saved = self.imp().saved.borrow();
        let text = self.pattern_text();
        let chosen = saved.iter().position(|(pattern, _)| *pattern == text);
        for (index, (_, button)) in saved.iter().enumerate() {
            button.set_active(chosen == Some(index));
        }
    }

    /// Shows `facts`, the selection as it is now.
    pub(crate) fn show_facts(&self, facts: Facts) {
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
        let mut warnings = Vec::new();
        if !facts.empty_files.is_empty() {
            let card = facts.card && !facts.phone;
            warnings.push(empty_text(&facts.empty_files, card));
        }
        if !facts.badly_named.is_empty() {
            let text = badly_named_text(&facts.badly_named);
            warnings.push(glib::markup_escape_text(&text).to_string());
        }
        let warn = !warnings.is_empty();
        imp.warning_banner.set_visible(warn);
        imp.warning_banner.set_revealed(warn);
        if warn {
            imp.warning_banner.set_title(&warnings.join(" "));
        }
        self.show_sessions(&facts.sessions);
        imp.facts.replace(Some(facts));
        self.show_recent();
        self.show_after();
        self.update_name_hints();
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
                    panel.offer_names();
                    panel.update_preview();
                }
            ));
            imp.sessions_group.add(&row.row);
            rows.push(row);
        }
        imp.session_rows.replace(rows);
    }

    /// The session names used lately, as buttons under the sessions.
    fn show_recent(&self) {
        let imp = self.imp();
        let (row, _) = self.recent_widgets();
        // After the rows of the sessions, which may have been made again.
        if imp.recent_shown.replace(false) {
            imp.sessions_group.remove(row);
        }
        self.offer_names();
        if !imp.recent_buttons.borrow().is_empty() {
            imp.sessions_group.add(row);
            imp.recent_shown.set(true);
        }
    }

    /// Puts the names on the buttons, with the day of the session a click
    /// gives them to: another one once that has a name. The buttons stay,
    /// and with them the focus of the keyboard.
    fn offer_names(&self) {
        let imp = self.imp();
        let names = {
            let facts = imp.facts.borrow();
            let Some(facts) = facts.as_ref() else {
                return;
            };
            let day = (self.session_to_name())
                .and_then(|session| facts.sessions.get(session))
                .and_then(|session| session.day.as_ref());
            session_names::offered(&facts.recent_names, day, OFFERED_NAMES, day_of_name)
        };
        let (_, list) = self.recent_widgets();
        let mut buttons = imp.recent_buttons.borrow_mut();
        while buttons.len() > names.len() {
            if let Some(button) = buttons.pop() {
                list.remove(&button);
            }
        }
        while buttons.len() < names.len() {
            let button = self.recent_button();
            list.append(&button);
            buttons.push(button);
        }
        for (button, name) in buttons.iter().zip(&names) {
            if let Some(label) = button.child().and_downcast::<gtk::Label>() {
                label.set_label(name);
            }
        }
    }

    fn recent_widgets(&self) -> (&adw::PreferencesRow, &adw::WrapBox) {
        let imp = self.imp();
        let list = imp.recent_box.get_or_init(|| {
            adw::WrapBox::builder()
                .child_spacing(6)
                .line_spacing(6)
                .build()
        });
        let row = imp.recent_row.get_or_init(|| {
            // Translators: above the session names used lately.
            let title = gettext("Recent:");
            let label = gtk::Label::builder()
                .label(&title)
                .xalign(0.0)
                .css_classes(["caption", "dimmed"])
                .build();
            let content = row_box();
            content.append(&label);
            content.append(list);
            adw::PreferencesRow::builder()
                .title(title)
                .activatable(false)
                .focusable(false)
                .child(&content)
                .build()
        });
        (row, list)
    }

    fn recent_button(&self) -> gtk::Button {
        let label = gtk::Label::builder()
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .max_width_chars(24)
            .css_classes(["caption"])
            .build();
        let button = gtk::Button::builder()
            .child(&label)
            .tooltip_text(gettext("Use This Name"))
            .build();
        button.connect_clicked(glib::clone!(
            #[weak(rename_to = panel)]
            self,
            #[weak]
            label,
            move |_| panel.use_name(&label.label())
        ));
        button
    }

    /// The session a name goes to: the first without one, or the last.
    fn session_to_name(&self) -> Option<usize> {
        let rows = self.imp().session_rows.borrow();
        (rows.iter())
            .position(|r| r.entry.text().trim().is_empty())
            .or(rows.len().checked_sub(1))
    }

    fn use_name(&self, name: &str) {
        let entry = self
            .session_to_name()
            .map(|session| self.imp().session_rows.borrow()[session].entry.clone());
        if let Some(entry) = entry {
            entry.set_text(name);
        }
    }

    /// The template to write, when it is on and says anything.
    pub(crate) fn template(&self) -> Option<Template> {
        let settings = self.settings();
        let text = |key: &str| settings.string(key).to_string();
        let template = Template {
            author: text("template-author"),
            rights: text("template-rights"),
            keywords: text("template-keywords"),
            place: text("template-place"),
            description: text("template-description"),
        };
        (settings.boolean("template-enabled") && !template.is_empty()).then_some(template)
    }

    /// The buttons of the recent names (debug builds, for the tour).
    #[cfg(debug_assertions)]
    pub(crate) fn recent_list(&self) -> Option<adw::WrapBox> {
        self.imp().recent_box.get().cloned()
    }

    /// A name is optional unless the pattern needs it (PLAN.md 4.3).
    fn update_name_hints(&self) {
        let imp = self.imp();
        let facts = imp.facts.borrow();
        let Some(facts) = facts.as_ref() else {
            return;
        };
        let patterns = imp.patterns.borrow();
        for (row, session) in imp.session_rows.borrow().iter().zip(&facts.sessions) {
            let needed = patterns.as_ref().is_some_and(|p| needs_name(p, session));
            let hint = if needed {
                // Translators: the empty field of a session name, when the
                // pattern of the path has {session}.
                gettext("Name (required by this pattern)")
            } else {
                // Translators: the empty field of a session name.
                gettext("Name (optional)")
            };
            row.entry.set_placeholder_text(Some(&hint));
        }
    }

    fn pattern_changed(&self) {
        let imp = self.imp();
        let text = imp.pattern_row.text();
        // Marks the field and saves a pattern that can work.
        let _ = read_pattern(&imp.pattern_row, self.settings(), "path-pattern");
        imp.patterns.replace(self.parse_patterns().ok());

        imp.syncing.set(true);
        imp.presets.set_active_name(Some(preset_of(&text)));
        imp.syncing.set(false);
        self.mark_saved();
        self.update_name_hints();
        self.update_preview();
    }

    fn set_pattern(&self, pattern: &str) {
        let imp = self.imp();
        // Setting a text empties the field first: one change.
        imp.syncing.set(true);
        imp.pattern_row.set_text(pattern);
        imp.syncing.set(false);
        self.pattern_changed();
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
            Some(preset) => self.set_pattern(preset.pattern),
            None => {
                imp.pattern_row.grab_focus();
            }
        }
    }

    fn update_preview(&self) {
        let imp = self.imp();
        let facts = imp.facts.borrow();
        let path = self.parse_patterns().map(|patterns| {
            facts
                .as_ref()
                .and_then(|f| f.sample.as_ref())
                .map(|(file, key)| {
                    let names = imp.session_names.borrow();
                    let session = names.get(key).map_or("", String::as_str);
                    let digits = self.counter_digits();
                    let pattern = patterns.of(file.kind);
                    preview_path(pattern, file, session, PREVIEW_COUNTER, digits)
                })
                .unwrap_or_default()
        });
        imp.preview_row.show(&path);
        drop(facts);
        self.update_start();
    }

    /// The pattern in the field.
    pub(crate) fn pattern_text(&self) -> String {
        self.imp().pattern_row.text().to_string()
    }

    /// The pattern of the videos, when they have one of their own.
    pub(crate) fn video_pattern_text(&self) -> Option<String> {
        let settings = self.settings();
        settings
            .boolean("video-pattern-enabled")
            .then(|| settings.string("video-pattern").to_string())
    }

    /// The least number of digits of `{counter}`.
    pub(crate) fn counter_digits(&self) -> usize {
        usize::try_from(self.settings().int("counter-digits")).unwrap_or(1)
    }

    fn parse_patterns(&self) -> Result<Patterns, PatternError> {
        Patterns::parse(&self.pattern_text(), self.video_pattern_text().as_deref())
    }

    /// The name given to the session `key`.
    pub(crate) fn session_name(&self, key: &str) -> String {
        self.imp()
            .session_names
            .borrow()
            .get(key)
            .map_or_else(String::new, |name| name.trim().to_owned())
    }

    /// The import can start: a valid pattern, a name for each session if
    /// it needs them, and room on the disk when that is known.
    /// A screen reader hears why the button cannot be clicked, when it
    /// cannot but for no selection.
    fn update_start(&self) {
        let imp = self.imp();
        let facts = imp.facts.borrow();
        let patterns = imp.patterns.borrow();
        let not_yet = facts.as_ref().and_then(|facts| {
            let names = imp.session_names.borrow();
            let named = |s: &SessionFacts| names.get(&s.key).is_some_and(|n| !n.trim().is_empty());
            let Some(p) = patterns.as_ref() else {
                return Some(NotYet::Pattern);
            };
            if !facts.sessions.iter().all(|s| !needs_name(p, s) || named(s)) {
                return Some(NotYet::Names);
            }
            (facts.free).and_then(|free| (free < space_needed(facts.size)).then_some(NotYet::Space))
        });
        let ready = facts.as_ref().is_some_and(|facts| facts.files > 0) && not_yet.is_none();
        imp.start_button.set_sensitive(ready);
        let button = &imp.start_button;
        match not_yet {
            Some(why) => {
                button.update_property(&[gtk::accessible::Property::Description(&why.text())]);
            }
            None => button.reset_property(gtk::AccessibleProperty::Description),
        }
    }

    /// “Start Import”, which tells a screen reader why it cannot be clicked
    /// (debug builds, for the tour).
    #[cfg(debug_assertions)]
    pub(crate) fn start_button(&self) -> gtk::Button {
        self.imp().start_button.get()
    }

    /// The path in the preview now (debug builds, for the tour).
    #[cfg(debug_assertions)]
    pub(crate) fn preview_text(&self) -> String {
        self.imp().preview_row.text()
    }

    /// The pattern in the field is valid (debug builds, for the tour).
    #[cfg(debug_assertions)]
    pub(crate) fn pattern_is_valid(&self) -> bool {
        self.imp().patterns.borrow().is_some() && !self.imp().pattern_row.has_css_class("error")
    }
}

/// What keeps an import from starting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NotYet {
    Pattern,
    Names,
    Space,
}

impl NotYet {
    /// What a screen reader hears at “Start Import”.
    pub(crate) fn text(self) -> String {
        match self {
            // Translators: why “Start Import” cannot be clicked, for a screen reader.
            Self::Pattern => gettext("The pattern cannot work"),
            // Translators: why “Start Import” cannot be clicked, for a screen reader.
            Self::Names => gettext("Name every session first"),
            // Translators: why “Start Import” cannot be clicked, for a screen reader.
            Self::Space => gettext("Not enough space on the disk"),
        }
    }
}

/// What a row of the sessions has: a title above something else.
fn row_box() -> gtk::Box {
    gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(6)
        .margin_top(9)
        .margin_bottom(9)
        .margin_start(12)
        .margin_end(12)
        .build()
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
    let content = row_box();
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

/// A pattern of the selected files of `session` has `{session}`.
fn needs_name(patterns: &Patterns, session: &SessionFacts) -> bool {
    (session.photos && patterns.of(Kind::Photo).uses_session())
        || (session.videos && patterns.of(Kind::Video).uses_session())
}

/// The path `pattern` gives `file` in a session named `session`, with the
/// number `counter` in at least `digits` digits.
pub(super) fn preview_path(
    pattern: &Pattern,
    file: &MediaFile,
    session: &str,
    counter: u64,
    digits: usize,
) -> String {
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
    target_path(pattern, file, session, counter, digits, &kind)
        .to_string_lossy()
        .into_owned()
}

/// “1 file has 0 bytes (P1021402.JPG). …”, with the names as markup.
fn empty_text(names: &[String], card: bool) -> String {
    let count = count(names.len());
    let list = glib::markup_escape_text(&names.join(", "));
    let text = if card {
        ngettext(
            "{n} file has 0 bytes ({files}). This is usually a sign of a damaged card: it will not be copied.",
            "{n} files have 0 bytes ({files}). This is usually a sign of a damaged card: they will not be copied.",
            count,
        )
    } else {
        ngettext(
            // Translators: of files in a folder or on an iPhone.
            "{n} file has 0 bytes ({files}) and will not be copied.",
            "{n} files have 0 bytes ({files}) and will not be copied.",
            count,
        )
    };
    text.replace("{n}", &names.len().to_string())
        .replace("{files}", &list)
}

/// The files `names` whose names are not in UTF-8, which are not imported:
/// before the start and when a card is not imported by itself.
pub(crate) fn badly_named_text(names: &[String]) -> String {
    ngettext(
        "{n} file has a name that is not in UTF-8 and cannot be imported: {names}.",
        "{n} files have names that are not in UTF-8 and cannot be imported: {names}.",
        count(names.len()),
    )
    .replace("{n}", &names.len().to_string())
    .replace("{names}", &names.join(", "))
}

/// “Import of 141 files”, the title of the panel.
fn title_text(files: usize) -> String {
    let count = count(files);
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
        // In whole minutes, up.
        super::time_text(seconds.div_ceil(60) * 60)
    };
    // Translators: in the bar of the import panel.
    gettext("Estimated time: {time}").replace("{time}", &time)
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
            taken: Some(Taken::new(
                LocalTime::from_exif("2026:10:25 09:05:12", None).unwrap(),
                DateSource::Exif,
            )),
            camera: Some("DC-S5M2".to_owned()),
            duration: None,
            key: None,
            on_disk: OnDisk::New,
        }
    }

    #[test]
    fn empty_files_say_a_card_is_damaged_only_of_a_card() {
        let names = ["100/a&b.JPG".to_owned(), "100/c.JPG".to_owned()];
        assert_eq!(
            empty_text(&names[..1], true),
            "1 file has 0 bytes (100/a&amp;b.JPG). This is usually a sign of a damaged card: it will not be copied."
        );
        assert_eq!(
            empty_text(&names[..1], false),
            "1 file has 0 bytes (100/a&amp;b.JPG) and will not be copied."
        );
        assert_eq!(
            empty_text(&names, false),
            "2 files have 0 bytes (100/a&amp;b.JPG, 100/c.JPG) and will not be copied."
        );
    }

    #[test]
    fn files_with_names_not_in_utf8_are_named() {
        assert_eq!(
            badly_named_text(&["100/\u{fffd}d.JPG".to_owned()]),
            "1 file has a name that is not in UTF-8 and cannot be imported: 100/\u{fffd}d.JPG."
        );
        assert_eq!(
            badly_named_text(&["a.JPG".to_owned(), "b.JPG".to_owned()]),
            "2 files have names that are not in UTF-8 and cannot be imported: a.JPG, b.JPG."
        );
    }

    #[test]
    fn the_preview_is_the_path_of_a_selected_file() {
        let path = |text: &str, session: &str| {
            preview_path(&Pattern::parse(text).unwrap(), &file(), session, 1, 4)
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
    fn a_session_needs_a_name_for_the_files_whose_pattern_has_it() {
        let session = |photos, videos| SessionFacts {
            key: String::new(),
            title: String::new(),
            day: None,
            photos,
            videos,
        };
        let both = Patterns::parse("{session}/{name}{ext}", None).unwrap();
        assert!(needs_name(&both, &session(true, false)));
        assert!(needs_name(&both, &session(false, true)));
        let videos = Patterns::parse("{name}{ext}", Some("{session}{ext}")).unwrap();
        assert!(!needs_name(&videos, &session(true, false)));
        assert!(needs_name(&videos, &session(true, true)));
        let photos = Patterns::parse("{session}{ext}", Some("{name}{ext}")).unwrap();
        assert!(needs_name(&photos, &session(true, true)));
        assert!(!needs_name(&photos, &session(false, true)));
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
