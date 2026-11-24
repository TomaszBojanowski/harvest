// SPDX-License-Identifier: GPL-3.0-or-later

//! The screen after an import (PLAN.md 5; docs/makiety/README.md, 04): the
//! result, its numbers and the files with a problem.

use std::cell::RefCell;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::{gettext, ngettext};
use gtk::glib;

use crate::db::{FileRecord, FileState};
use crate::import::Outcome;

/// What the window knows of a finished import.
#[derive(Clone, Debug)]
pub struct SummaryFacts {
    pub outcome: Outcome,
    pub files: Vec<FileRecord>,
    /// “LUMIX → ~/Pictures · 16.1 GB · 2 min 51 s”.
    pub details: String,
}

mod imp {
    use super::*;

    #[derive(Default, gtk::CompositeTemplate)]
    #[template(resource = "/me/bojanowski/Harvest/ui/import-summary.ui")]
    pub struct ImportSummary {
        #[template_child]
        pub icon: TemplateChild<gtk::Image>,
        #[template_child]
        pub headline: TemplateChild<gtk::Label>,
        #[template_child]
        pub details: TemplateChild<gtk::Label>,
        #[template_child]
        pub numbers: TemplateChild<adw::WrapBox>,
        #[template_child]
        pub problems_group: TemplateChild<adw::PreferencesGroup>,
        #[template_child]
        pub problems: TemplateChild<gtk::ListBox>,
        #[template_child]
        pub done_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub resume_button: TemplateChild<gtk::Button>,
        pub cells: RefCell<Vec<gtk::Box>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for ImportSummary {
        const NAME: &'static str = "ImportSummary";
        type Type = super::ImportSummary;
        type ParentType = adw::Bin;

        fn class_init(klass: &mut Self::Class) {
            klass.bind_template();
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for ImportSummary {}
    impl WidgetImpl for ImportSummary {}
    impl BinImpl for ImportSummary {}
}

glib::wrapper! {
    pub struct ImportSummary(ObjectSubclass<imp::ImportSummary>)
        @extends adw::Bin, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl ImportSummary {
    pub fn show_facts(&self, facts: &SummaryFacts) {
        let imp = self.imp();
        let outcome = &facts.outcome;
        let clean = outcome.is_clean();
        imp.icon.set_icon_name(Some(if clean {
            "object-select-symbolic"
        } else {
            "dialog-warning-symbolic"
        }));
        for class in ["success", "warning"] {
            imp.icon.remove_css_class(class);
        }
        imp.icon
            .add_css_class(if clean { "success" } else { "warning" });
        imp.headline.set_label(&headline_text(outcome));
        imp.resume_button.set_visible(outcome.interrupted);
        imp.resume_button.set_label(&resume_label(outcome));
        if outcome.interrupted {
            imp.done_button.remove_css_class("suggested-action");
        } else {
            imp.done_button.add_css_class("suggested-action");
        }
        imp.details.set_label(&facts.details);

        for cell in imp.cells.take() {
            imp.numbers.remove(&cell);
        }
        let mut cells = Vec::new();
        let count = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
        let copied = outcome.verified - outcome.duplicates;
        let warnings = outcome.warnings + outcome.missing.len();
        let mut numbers = vec![
            (
                copied,
                ngettext("verified", "verified", count(copied)),
                false,
            ),
            (
                outcome.duplicates,
                // Translators: files found at the destination, under a number.
                ngettext(
                    "already on disk",
                    "already on disk",
                    count(outcome.duplicates),
                ),
                false,
            ),
            (
                warnings,
                ngettext("warning", "warnings", count(warnings)),
                warnings > 0,
            ),
            (
                outcome.errors,
                ngettext("error", "errors", count(outcome.errors)),
                outcome.errors > 0,
            ),
        ];
        if outcome.pending > 0 {
            numbers.push((
                outcome.pending,
                // Translators: files an interrupted import did not get to,
                // under a number.
                ngettext("left", "left", count(outcome.pending)),
                true,
            ));
        }
        for (number, caption, marked) in numbers {
            let cell = number_cell(number, &caption, marked);
            imp.numbers.append(&cell);
            cells.push(cell);
        }
        imp.cells.replace(cells);

        imp.problems.remove_all();
        let problems = problem_rows(&facts.files, outcome);
        imp.problems_group.set_visible(!problems.is_empty());
        for (name, reason) in problems {
            let row = adw::ActionRow::builder()
                .title(glib::markup_escape_text(&name).as_str())
                .subtitle(glib::markup_escape_text(&reason).as_str())
                .build();
            let image = gtk::Image::from_icon_name("dialog-warning-symbolic");
            image.add_css_class("warning");
            image.set_accessible_role(gtk::AccessibleRole::Presentation);
            row.add_prefix(&image);
            imp.problems.append(&row);
        }
    }

    /// Gives the keyboard focus to what comes next: finishing a stopped
    /// import, or leaving the summary.
    pub fn focus_next(&self) {
        let imp = self.imp();
        if imp.resume_button.is_visible() {
            imp.resume_button.grab_focus();
        } else {
            imp.done_button.grab_focus();
        }
    }

    /// The button that leaves the summary (debug builds, for the tour).
    #[cfg(debug_assertions)]
    pub fn done_button(&self) -> gtk::Button {
        self.imp().done_button.clone()
    }

    /// The button that finishes a stopped import (debug builds, for the
    /// tour).
    #[cfg(debug_assertions)]
    pub fn resume_button(&self) -> gtk::Button {
        self.imp().resume_button.clone()
    }

    /// The headline now (debug builds, for the tour).
    #[cfg(debug_assertions)]
    pub fn headline(&self) -> String {
        self.imp().headline.label().to_string()
    }
}

fn number_cell(number: usize, caption: &str, marked: bool) -> gtk::Box {
    let value = gtk::Label::builder()
        .label(number.to_string())
        .xalign(0.0)
        .css_classes(["title-1", "numeric"])
        .build();
    let text = gtk::Label::builder()
        .label(caption)
        .xalign(0.0)
        .css_classes(["caption", "dimmed"])
        .build();
    if marked {
        value.add_css_class("warning");
    }
    let cell = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .build();
    cell.append(&value);
    cell.append(&text);
    cell
}

/// “140 files copied and verified”, or what went wrong.
fn headline_text(outcome: &Outcome) -> String {
    let count = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
    if outcome.interrupted {
        let left = outcome.pending + outcome.to_try_again;
        return ngettext(
            "Import Stopped: {n} File Left",
            "Import Stopped: {n} Files Left",
            count(left),
        )
        .replace("{n}", &left.to_string());
    }
    let copied = outcome.verified - outcome.duplicates;
    if copied == 0 && outcome.duplicates > 0 && outcome.errors == 0 {
        return ngettext(
            "{n} File Already on Disk",
            "{n} Files Already on Disk",
            count(outcome.duplicates),
        )
        .replace("{n}", &outcome.duplicates.to_string());
    }
    ngettext(
        "{n} File Copied and Verified",
        "{n} Files Copied and Verified",
        count(copied),
    )
    .replace("{n}", &copied.to_string())
}

/// “Finish the Import”, or “Try 47 Files Again” when only the files the
/// card did not give are left (D43).
fn resume_label(outcome: &Outcome) -> String {
    if outcome.pending > 0 || outcome.to_try_again == 0 {
        return gettext("_Finish the Import");
    }
    ngettext(
        "_Try {n} File Again",
        "_Try {n} Files Again",
        u32::try_from(outcome.to_try_again).unwrap_or(u32::MAX),
    )
    .replace("{n}", &outcome.to_try_again.to_string())
}

/// The files to name on the screen, with why.
fn problem_rows(files: &[FileRecord], outcome: &Outcome) -> Vec<(String, String)> {
    let abandoned = files
        .iter()
        .filter(|f| f.error.as_deref() == Some("abandoned"))
        .count();
    let mut rows: Vec<(String, String)> = files
        .iter()
        .filter(|f| f.state == FileState::Error || f.error.is_some())
        .filter(|f| f.error.as_deref() != Some("abandoned"))
        .map(|f| {
            let name = f.source_path.rsplit('/').next().unwrap_or(&f.source_path);
            (
                name.to_owned(),
                issue_text(f.error.as_deref().unwrap_or("")),
            )
        })
        .collect();
    if abandoned > 0 {
        let count = u32::try_from(abandoned).unwrap_or(u32::MAX);
        rows.push((
            ngettext("{n} file", "{n} files", count).replace("{n}", &abandoned.to_string()),
            issue_text("abandoned"),
        ));
    }
    for path in &outcome.missing {
        // Translators: a verified copy that is not at its place at the end.
        rows.push((path.clone(), gettext("the copy is missing or incomplete")));
    }
    rows
}

/// What the log says of a file, for people.
pub fn issue_text(issue: &str) -> String {
    if let Some(detail) = issue
        .strip_prefix("source: ")
        .or_else(|| issue.strip_prefix("unreadable: "))
    {
        // Translators: {reason} is an error of the system.
        return gettext("cannot read it from the card: {reason}").replace("{reason}", detail);
    }
    if let Some(detail) = issue.strip_prefix("sidecar: ") {
        // Translators: {reason} is an error. A sidecar is the XMP file next
        // to a photo.
        return gettext("cannot write the XMP sidecar: {reason}").replace("{reason}", detail);
    }
    if let Some(detail) = issue.strip_prefix("target: ") {
        // Translators: {reason} is an error of the system.
        return gettext("cannot write the copy: {reason}").replace("{reason}", detail);
    }
    match issue {
        // Translators: of a file on a card, usually a sign of a damaged card.
        "empty" => gettext("the file has 0 bytes on the card and was not copied"),
        "source_changed" => gettext("the file on the card is gone or different"),
        // Translators: of a file left when an import was ended.
        "abandoned" => gettext("not copied: the import was ended"),
        "no_space" => gettext("the disk is full"),
        "mismatch" => gettext("the copy differs from the card, twice"),
        "target_exists" => gettext("a file with this name appeared"),
        "cannot_keep_files" => gettext("the destination cannot refuse to overwrite files"),
        "time_not_kept" => gettext("the disk did not keep the time of the file"),
        other => other.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn outcome(verified: usize, duplicates: usize, pending: usize) -> Outcome {
        Outcome {
            interrupted: pending > 0,
            verified,
            duplicates,
            pending,
            ..Outcome::default()
        }
    }

    #[test]
    fn the_files_the_card_did_not_give_are_tried_again() {
        let mut stopped = outcome(263, 0, 237);
        stopped.errors = 47;
        stopped.to_try_again = 47;
        assert_eq!(resume_label(&stopped), "_Finish the Import");
        assert_eq!(headline_text(&stopped), "Import Stopped: 284 Files Left");
        let mut only_errors = outcome(263, 0, 0);
        only_errors.interrupted = true;
        only_errors.errors = 47;
        only_errors.to_try_again = 47;
        assert_eq!(resume_label(&only_errors), "_Try 47 Files Again");
    }

    #[test]
    fn the_headline_says_what_the_import_did() {
        assert_eq!(
            headline_text(&outcome(5, 0, 0)),
            "5 Files Copied and Verified"
        );
        assert_eq!(headline_text(&outcome(5, 5, 0)), "5 Files Already on Disk");
        assert_eq!(
            headline_text(&outcome(2, 0, 3)),
            "Import Stopped: 3 Files Left"
        );
        assert_eq!(
            headline_text(&outcome(2, 0, 1)),
            "Import Stopped: 1 File Left"
        );
    }

    #[test]
    fn a_problem_is_said_for_people() {
        assert_eq!(issue_text("no_space"), "the disk is full");
        assert_eq!(
            issue_text("source: Input/output error"),
            "cannot read it from the card: Input/output error"
        );
    }
}
