// SPDX-License-Identifier: GPL-3.0-or-later

//! The row under the field of a pattern of a path, in the import panel and
//! the preferences: a path the pattern gives or what is wrong with it, and
//! the link to the list of tokens.

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::gettext;
use gtk::{gio, glib};

use crate::pattern::{Pattern, PatternError};

mod imp {
    use super::*;

    #[derive(Default, gtk::CompositeTemplate)]
    #[template(resource = "/me/bojanowski/Harvest/ui/path-preview.ui")]
    pub(crate) struct PathPreview {
        #[template_child]
        pub(crate) preview_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub(crate) tokens_label: TemplateChild<gtk::Label>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for PathPreview {
        const NAME: &'static str = "HarvestPathPreview";
        type Type = super::PathPreview;
        type ParentType = adw::PreferencesRow;

        fn class_init(klass: &mut Self::Class) {
            klass.bind_template();
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for PathPreview {
        fn constructed(&self) {
            self.parent_constructed();
            self.obj().set_link();
        }
    }

    impl WidgetImpl for PathPreview {}
    impl ListBoxRowImpl for PathPreview {}
    impl PreferencesRowImpl for PathPreview {}
}

glib::wrapper! {
    pub(crate) struct PathPreview(ObjectSubclass<imp::PathPreview>)
        @extends adw::PreferencesRow, gtk::ListBoxRow, gtk::Widget,
        @implements gtk::Accessible, gtk::Actionable, gtk::Buildable, gtk::ConstraintTarget;
}

impl PathPreview {
    fn set_link(&self) {
        let label = &self.imp().tokens_label;
        // Translators: a link under the pattern of a path.
        let link = glib::markup_escape_text(&gettext("list of tokens"));
        label.set_markup(&format!("<a href=\"tokens\">{link}</a>"));
        label.connect_activate_link(glib::clone!(
            #[weak(rename_to = row)]
            self,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |_, _| {
                if let Err(e) = row.activate_action("win.pattern-tokens", None) {
                    glib::g_warning!("harvest", "cannot show the tokens: {e}");
                }
                glib::Propagation::Stop
            }
        ));
    }

    /// Shows a path the pattern gives, or what is wrong with the pattern.
    pub(crate) fn show(&self, path: &Result<String, PatternError>) {
        let markup = match path {
            Ok(path) => preview_markup(path),
            Err(e) => glib::markup_escape_text(&error_text(e)).to_string(),
        };
        self.imp().preview_label.set_markup(&markup);
    }

    /// The text of the row now (debug builds, for the tour).
    #[cfg(debug_assertions)]
    pub(crate) fn text(&self) -> String {
        self.imp().preview_label.text().to_string()
    }
}

/// The saved patterns of `settings`, each with its name before it.
pub(super) fn saved_patterns(settings: &gio::Settings) -> Vec<(String, String)> {
    settings
        .value("patterns")
        .get()
        .expect("the type of the key")
}

/// The pattern in the field `row`, marked when it cannot work; one that
/// can is saved in `key`.
pub(super) fn read_pattern(
    row: &adw::EntryRow,
    settings: &gio::Settings,
    key: &str,
) -> Result<Pattern, PatternError> {
    let text = row.text();
    let parsed = Pattern::parse(&text);
    if parsed.is_ok() {
        row.remove_css_class("error");
        if settings.string(key) != text
            && let Err(e) = settings.set_string(key, &text)
        {
            glib::g_warning!("harvest", "cannot save the pattern: {e}");
        }
    } else {
        row.add_css_class("error");
    }
    parsed
}

/// “Preview: 2026/2026-10-25/P1021394.JPG”, the path in monospace.
fn preview_markup(path: &str) -> String {
    let path = format!("<tt>{}</tt>", glib::markup_escape_text(path));
    // Translators: under the pattern of a path; {path} is an example of
    // the path it gives.
    gettext("Preview: {path}").replace("{path}", &path)
}

/// What is wrong with a pattern.
pub(super) fn error_text(error: &PatternError) -> String {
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
        // Translators: {session}, {date} and {YYYY} are tokens of the name
        // of an album, keep them as they are.
        PatternError::NotInAlbum => {
            gettext("The name of an album may have {session}, {date} and {YYYY}")
        }
        PatternError::UnknownModifier(modifier) => {
            // Translators: {modifier} is what was typed after a “|” in a
            // token of a pattern.
            gettext("There is no modifier {modifier}").replace("{modifier}", modifier)
        }
        PatternError::BadSlice(slice) => {
            // Translators: {slice} is what was typed after a “|” in a token
            // of a pattern, 1:4 is an example: keep it as it is.
            gettext("{slice} is not a range such as 1:4").replace("{slice}", slice)
        }
    }
}

/// The dialog of the tokens of a pattern and its modifiers, over `parent`;
/// with `{exif:Key}` where files are renamed.
pub(super) fn show_tokens(parent: &impl IsA<gtk::Widget>, with_exif: bool) {
    let dialog = adw::AlertDialog::new(Some(&gettext("Path Tokens")), None);
    dialog.set_body_use_markup(true);
    dialog.set_body(&tokens_markup(with_exif));
    dialog.add_response("close", &gettext("_Close"));
    dialog.present(Some(parent));
}

/// The tokens of a pattern and its modifiers, with what each stands for,
/// as the body of a dialog; with `{exif:Key}` where files are renamed.
pub(super) fn tokens_markup(with_exif: bool) -> String {
    let mut tokens = vec![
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
        ("{date}", gettext("date, such as 2026-10-25")),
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
        (
            "{num}",
            // Translators: what a token of a path pattern stands for.
            gettext("number from the original name, such as 1234"),
        ),
        // Translators: what a token of a path pattern stands for.
        ("{w}", gettext("day of the week, 1 for Monday")),
        // Translators: what a token of a path pattern stands for.
        ("{subsec}", gettext("fraction of the second")),
        // Translators: what a token of a path pattern stands for.
        ("{folder}", gettext("name of the folder of the file")),
    ];
    if with_exif {
        tokens.push((
            "{exif:Key}",
            // Translators: what a token of a path pattern stands for; keep
            // {exif:LensModel} as it is.
            gettext("EXIF field, such as {exif:LensModel}"),
        ));
    }
    let modifiers = [
        // Translators: what a modifier of a token of a path pattern does.
        ("{camera|lower}", gettext("lower case")),
        // Translators: what a modifier of a token of a path pattern does.
        ("{camera|upper}", gettext("upper case")),
        // Translators: what a modifier of a token of a path pattern does.
        ("{name|1:4}", gettext("characters 1 to 4")),
        // Translators: what a modifier of a token of a path pattern does.
        (
            "{session|default:none}",
            gettext("“none” where it is empty"),
        ),
    ];
    let line = |(token, what): &(&str, String)| {
        format!("<tt>{token}</tt> {}", glib::markup_escape_text(what))
    };
    let tokens: Vec<String> = tokens.iter().map(line).collect();
    let modifiers: Vec<String> = modifiers.iter().map(line).collect();
    format!("{}\n\n{}", tokens.join("\n"), modifiers.join("\n"))
}
