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
    /// The name of the source.
    pub source: String,
    /// The source is a card, not a folder.
    pub card: bool,
}

/// The lists of files with a problem (D44).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Group {
    /// Not copied, or not finished.
    Errors,
    /// Copied, with something not right.
    Warnings,
    /// Not copied, on purpose.
    Skipped,
}

/// A file with a problem, for its list.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Problem {
    group: Group,
    name: String,
    /// What happened, plainly.
    text: String,
    /// The error of the system, for the tooltip and a screen reader.
    detail: Option<String>,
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
        pub note: TemplateChild<gtk::Label>,
        #[template_child]
        pub details: TemplateChild<gtk::Label>,
        #[template_child]
        pub numbers: TemplateChild<adw::WrapBox>,
        #[template_child]
        pub errors_group: TemplateChild<adw::PreferencesGroup>,
        #[template_child]
        pub errors_list: TemplateChild<gtk::ListBox>,
        #[template_child]
        pub warnings_group: TemplateChild<adw::PreferencesGroup>,
        #[template_child]
        pub warnings_list: TemplateChild<gtk::ListBox>,
        #[template_child]
        pub skipped_group: TemplateChild<adw::PreferencesGroup>,
        #[template_child]
        pub skipped_list: TemplateChild<gtk::ListBox>,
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
        let note = note_text(outcome, &facts.source, facts.card);
        imp.note.set_visible(note.is_some());
        for class in ["warning", "dimmed"] {
            imp.note.remove_css_class(class);
        }
        if let Some((text, warning)) = note {
            imp.note.set_label(&text);
            imp.note
                .add_css_class(if warning { "warning" } else { "dimmed" });
        }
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

        let problems = problems(&facts.files, outcome);
        for (group, box_, list) in [
            (Group::Errors, &imp.errors_group, &imp.errors_list),
            (Group::Warnings, &imp.warnings_group, &imp.warnings_list),
            (Group::Skipped, &imp.skipped_group, &imp.skipped_list),
        ] {
            list.remove_all();
            let mut any = false;
            for problem in problems.iter().filter(|p| p.group == group) {
                list.append(&problem_row(problem));
                any = true;
            }
            box_.set_visible(any);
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

    /// The line under the headline, when it is shown (debug builds, for
    /// the tour).
    #[cfg(debug_assertions)]
    pub fn note(&self) -> Option<String> {
        let note = &self.imp().note;
        note.is_visible().then(|| note.label().to_string())
    }

    /// The headline now (debug builds, for the tour).
    #[cfg(debug_assertions)]
    pub fn headline(&self) -> String {
        self.imp().headline.label().to_string()
    }
}

/// The row of a file with a problem.
fn problem_row(problem: &Problem) -> adw::ActionRow {
    let row = adw::ActionRow::builder()
        .title(glib::markup_escape_text(&problem.name).as_str())
        .subtitle(glib::markup_escape_text(&problem.text).as_str())
        .build();
    if let Some(detail) = &problem.detail {
        row.set_tooltip_text(Some(detail));
        row.upcast_ref::<gtk::Widget>()
            .update_property(&[gtk::accessible::Property::Description(detail)]);
    }
    let (icon, class) = match problem.group {
        Group::Skipped => ("action-unavailable-symbolic", "dimmed"),
        Group::Errors | Group::Warnings => ("dialog-warning-symbolic", "warning"),
    };
    let image = gtk::Image::from_icon_name(icon);
    image.add_css_class(class);
    image.set_accessible_role(gtk::AccessibleRole::Presentation);
    row.add_prefix(&image);
    row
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

/// “140 files copied and verified”, or what went wrong: how many of how
/// many when some could not be copied (D44).
fn headline_text(outcome: &Outcome) -> String {
    let count = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
    if outcome.pending > 0 {
        let left = outcome.pending + outcome.to_try_again;
        return ngettext(
            "Import Stopped: {n} File Left",
            "Import Stopped: {n} Files Left",
            count(left),
        )
        .replace("{n}", &left.to_string());
    }
    if outcome.errors > 0 {
        let total = outcome.verified + outcome.errors;
        // Translators: {done} and {total} are numbers of files; the form
        // follows {total}.
        return ngettext(
            "Copied {done} of {total} File",
            "Copied {done} of {total} Files",
            count(total),
        )
        .replace("{done}", &outcome.verified.to_string())
        .replace("{total}", &total.to_string());
    }
    let copied = outcome.verified - outcome.duplicates;
    if copied == 0 && outcome.duplicates > 0 {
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

/// The line under the headline, and whether it warns: why a stopped import
/// stopped and how it goes on, or how many files could not be copied.
fn note_text(outcome: &Outcome, source: &str, card: bool) -> Option<(String, bool)> {
    let count = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
    if outcome.pending > 0 {
        let text = match (outcome.card_gone, card) {
            (true, true) => {
                gettext("Card {source} was removed. Put it back and choose “Finish the Import”.")
            }
            (true, false) => {
                gettext("Folder {source} is gone. When it is back, choose “Finish the Import”.")
            }
            (false, true) => {
                gettext("The import can be finished now or after putting the card back.")
            }
            (false, false) => gettext("The import can be finished now or later."),
        };
        return Some((text.replace("{source}", source), outcome.card_gone));
    }
    if outcome.to_try_again > 0 {
        let text = ngettext(
            "{n} file could not be read from the card",
            "{n} files could not be read from the card",
            count(outcome.to_try_again),
        );
        return Some((text.replace("{n}", &outcome.to_try_again.to_string()), true));
    }
    if outcome.errors > 0 {
        let text = ngettext(
            "{n} file could not be copied",
            "{n} files could not be copied",
            count(outcome.errors),
        );
        return Some((text.replace("{n}", &outcome.errors.to_string()), true));
    }
    None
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

/// The list of a file with `issue`.
fn group_of(state: FileState, issue: &str) -> Group {
    if state == FileState::Verified {
        return Group::Warnings;
    }
    match issue {
        "empty" | "source_changed" | "abandoned" => Group::Skipped,
        _ => Group::Errors,
    }
}

/// The files to name on the screen, with why: those that failed, copies
/// with something not right and copies not finished. A file left only
/// because the import stopped is in the number left.
fn problems(files: &[FileRecord], outcome: &Outcome) -> Vec<Problem> {
    let abandoned = files
        .iter()
        .filter(|f| f.error.as_deref() == Some("abandoned"))
        .count();
    let mut found: Vec<Problem> = files
        .iter()
        .filter(|f| match f.state {
            FileState::Error | FileState::Verified => f.error.is_some(),
            FileState::Pending | FileState::Copied => f
                .error
                .as_deref()
                .is_some_and(|e| e.starts_with("sidecar: ")),
            _ => false,
        })
        .filter(|f| f.error.as_deref() != Some("abandoned"))
        .map(|f| {
            let issue = f.error.as_deref().unwrap_or("");
            let (text, detail) = issue_text(issue);
            Problem {
                group: group_of(f.state, issue),
                name: f
                    .source_path
                    .rsplit('/')
                    .next()
                    .unwrap_or(&f.source_path)
                    .to_owned(),
                text,
                detail,
            }
        })
        .collect();
    if abandoned > 0 {
        let count = u32::try_from(abandoned).unwrap_or(u32::MAX);
        found.push(Problem {
            group: Group::Skipped,
            name: ngettext("{n} file", "{n} files", count).replace("{n}", &abandoned.to_string()),
            text: issue_text("abandoned").0,
            detail: None,
        });
    }
    for path in &outcome.missing {
        found.push(Problem {
            group: Group::Errors,
            name: path.clone(),
            // Translators: a verified copy that is not at its place at the end.
            text: gettext("The copy is missing or incomplete"),
            detail: None,
        });
    }
    found
}

/// What the log says of a file, plainly, and the error of the system
/// behind it, if there is one (D44).
pub fn issue_text(issue: &str) -> (String, Option<String>) {
    let (code, detail) = match issue.split_once(": ") {
        Some((code, detail)) => (code, Some(detail.to_owned())),
        None => (issue, None),
    };
    let text = match code {
        "source" | "unreadable" => gettext("The file could not be read from the card"),
        "sidecar" => gettext("The XMP file could not be written"),
        "target" => gettext("The copy could not be written"),
        // Translators: of a file on a card, usually a sign of a damaged card.
        "empty" => gettext("The file has 0 bytes on the card"),
        "source_changed" => gettext("The file on the card is gone or changed"),
        // Translators: of a file left when an import was ended.
        "abandoned" => gettext("Not copied, as the import was ended"),
        "no_space" => gettext("The disk ran out of space"),
        "mismatch" => gettext("The copy differed from the card twice"),
        "target_exists" => gettext("A file with this name appeared"),
        "cannot_keep_files" => gettext("The destination cannot keep files from being overwritten"),
        "time_not_kept" => gettext("The disk did not keep the time of the file"),
        _ => return (issue.to_owned(), None),
    };
    (text, detail)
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
    fn a_problem_is_said_plainly_with_the_error_aside() {
        assert_eq!(
            issue_text("no_space"),
            ("The disk ran out of space".to_owned(), None)
        );
        assert_eq!(
            issue_text("source: Input/output error (os error 5)"),
            (
                "The file could not be read from the card".to_owned(),
                Some("Input/output error (os error 5)".to_owned())
            )
        );
    }

    #[test]
    fn the_headline_tells_the_files_that_could_not_be_copied() {
        let mut ended = outcome(263, 0, 0);
        ended.errors = 47;
        assert_eq!(headline_text(&ended), "Copied 263 of 310 Files");
        assert_eq!(
            note_text(&ended, "LUMIX", true),
            Some(("47 files could not be copied".to_owned(), true))
        );
        let mut pulled = outcome(26, 0, 284);
        pulled.card_gone = true;
        assert_eq!(headline_text(&pulled), "Import Stopped: 284 Files Left");
        assert_eq!(
            note_text(&pulled, "LUMIX", true),
            Some((
                "Card LUMIX was removed. Put it back and choose “Finish the Import”.".to_owned(),
                true
            ))
        );
        assert_eq!(note_text(&outcome(5, 0, 0), "LUMIX", true), None);
    }

    fn file(state: FileState, error: Option<&str>) -> FileRecord {
        FileRecord {
            id: 1,
            position: 0,
            shot: 0,
            source_path: "DCIM/100/P1.JPG".to_owned(),
            size: 1,
            mtime_ns: 0,
            target_path: "P1.JPG".to_owned(),
            sha1: None,
            state,
            duplicate: false,
            error: error.map(str::to_owned),
            source_changed: false,
            session: None,
        }
    }

    #[test]
    fn errors_warnings_and_skipped_files_have_lists_of_their_own() {
        let files = [
            file(FileState::Error, Some("unreadable: Input/output error")),
            file(FileState::Error, Some("mismatch")),
            file(FileState::Verified, Some("time_not_kept")),
            file(FileState::Error, Some("empty")),
            file(FileState::Error, Some("source_changed")),
            file(FileState::Error, Some("abandoned")),
            file(
                FileState::Pending,
                Some("sidecar: cannot write the copy: x"),
            ),
            file(FileState::Pending, None),
            file(FileState::Verified, None),
        ];
        let groups: Vec<Group> = problems(&files, &Outcome::default())
            .iter()
            .map(|p| p.group)
            .collect();
        assert_eq!(
            groups,
            [
                Group::Errors,
                Group::Errors,
                Group::Warnings,
                Group::Skipped,
                Group::Skipped,
                Group::Errors,
                Group::Skipped,
            ]
        );
    }
}
