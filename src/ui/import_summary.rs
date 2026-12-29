// SPDX-License-Identifier: GPL-3.0-or-later

//! The screen after an import (PLAN.md 5; docs/makiety/README.md, 04;
//! D45): a few of the photos imported, the result, the files already on
//! disk in one line when the result does not say them, and the files with
//! a problem.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::{gettext, ngettext};
use gtk::glib;

use super::gate_card::{GateCard, GateFacts, stay_text};
use super::preview::Preview;
use super::upload_group::{UploadFacts, UploadGroup};
use crate::db::{FileRecord, FileState, file_name};
use crate::deletion::gate::{COPY_CHANGED, Gate};
use crate::import::{
    ISSUE_ABANDONED, ISSUE_CANNOT_KEEP, ISSUE_CHANGED, ISSUE_EMPTY, ISSUE_MISMATCH, ISSUE_NAME,
    ISSUE_NO_SPACE, ISSUE_TARGET_EXISTS, ISSUE_TIME, Outcome, Stop,
};
use crate::portal;
use crate::ui::window::day_and_time;
use crate::ui::{count, shift_text, system_said};

/// The photos of the import shown at most.
const PHOTOS: usize = 5;
/// The widths of the column, of the gate next to it, of what is between
/// them and of the margins of both (import-summary.ui).
const COLUMN: i32 = 560;
const GATE: i32 = 360;
const BETWEEN: i32 = 48;
const MARGINS: i32 = 24;

/// What the window knows of a finished import.
#[derive(Clone, Debug)]
pub(crate) struct SummaryFacts {
    pub(crate) outcome: Outcome,
    pub(crate) files: Vec<FileRecord>,
    /// Where from and to, how much and how long.
    pub(crate) details: SummaryDetails,
    /// The folder the paths of the files are relative to.
    pub(crate) root: PathBuf,
    /// The source is a card, not a folder.
    pub(crate) card: bool,
    /// The source is the files of an iPhone, which have no gate (D96).
    pub(crate) phone: bool,
    /// The cameras whose clocks were corrected, each with its shift in
    /// seconds (D79).
    pub(crate) clocks: Vec<(String, i64)>,
}

/// How an import can be gone on with from its details in the Log (D51).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct GoOn {
    pub(crate) import: i64,
    /// Files that could not be copied to try again; none to finish one
    /// that stopped.
    pub(crate) try_again: Option<u64>,
    /// Its source is not there: what stands instead of the button.
    pub(crate) absent: Option<String>,
}

/// “LUMIX → ~/Pictures · 16.1 GB · 2 min 51 s”, in parts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SummaryDetails {
    pub(crate) source: String,
    pub(crate) destination: PathBuf,
    /// The destination as it is shown, `~` for the home folder.
    pub(crate) shown_destination: String,
    pub(crate) size: String,
    /// How long it took, when it is over.
    pub(crate) time: Option<String>,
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
    /// Left out as the card changed, or left when the import was ended: no
    /// error (D40, D50).
    Abandoned,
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
    pub(crate) struct ImportSummary {
        #[template_child]
        pub(crate) thumbs: TemplateChild<gtk::Box>,
        #[template_child]
        pub(crate) headline: TemplateChild<gtk::Label>,
        #[template_child]
        pub(crate) note: TemplateChild<gtk::Label>,
        #[template_child]
        pub(crate) details: TemplateChild<adw::WrapBox>,
        #[template_child]
        pub(crate) numbers_line: TemplateChild<gtk::Label>,
        #[template_child]
        pub(crate) clocks_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub(crate) errors_group: TemplateChild<adw::PreferencesGroup>,
        #[template_child]
        pub(crate) errors_list: TemplateChild<gtk::ListBox>,
        #[template_child]
        pub(crate) warnings_group: TemplateChild<adw::PreferencesGroup>,
        #[template_child]
        pub(crate) warnings_list: TemplateChild<gtk::ListBox>,
        #[template_child]
        pub(crate) skipped_group: TemplateChild<adw::PreferencesGroup>,
        #[template_child]
        pub(crate) skipped_list: TemplateChild<gtk::ListBox>,
        #[template_child]
        pub(crate) abandoned_group: TemplateChild<adw::PreferencesGroup>,
        #[template_child]
        pub(crate) abandoned_list: TemplateChild<gtk::ListBox>,
        #[template_child]
        pub(crate) deleted_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub(crate) stay_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub(crate) phone_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub(crate) narrow: TemplateChild<adw::Breakpoint>,
        #[template_child]
        pub(crate) both_clamp: TemplateChild<adw::Clamp>,
        #[template_child]
        pub(crate) columns: TemplateChild<gtk::Grid>,
        #[template_child]
        pub(crate) column_clamp: TemplateChild<adw::Clamp>,
        #[template_child]
        pub(crate) buttons: TemplateChild<adw::WrapBox>,
        #[template_child]
        pub(crate) gate_clamp: TemplateChild<adw::Clamp>,
        #[template_child]
        pub(crate) gate_card: TemplateChild<GateCard>,
        #[template_child]
        pub(crate) upload_group: TemplateChild<UploadGroup>,
        #[template_child]
        pub(crate) done_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub(crate) resume_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub(crate) abandon_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub(crate) eject_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub(crate) eject_content: TemplateChild<adw::ButtonContent>,
        #[template_child]
        pub(crate) open_button: TemplateChild<gtk::Button>,
        /// The details of an import in the Log.
        pub(crate) in_log: std::cell::Cell<bool>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for ImportSummary {
        const NAME: &'static str = "ImportSummary";
        type Type = super::ImportSummary;
        type ParentType = adw::Bin;

        fn class_init(klass: &mut Self::Class) {
            UploadGroup::ensure_type();
            GateCard::ensure_type();
            klass.bind_template();
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for ImportSummary {
        fn constructed(&self) {
            self.parent_constructed();
            let obj = self.obj();
            self.narrow.connect_apply(glib::clone!(
                #[weak]
                obj,
                move |_| obj.place_gate(0, 1)
            ));
            self.narrow.connect_unapply(glib::clone!(
                #[weak]
                obj,
                move |_| obj.place_gate(1, 0)
            ));
            // Its font is known then.
            obj.connect_map(Self::Type::fit);
        }
    }
    impl WidgetImpl for ImportSummary {}
    impl BinImpl for ImportSummary {}
}

glib::wrapper! {
    pub(crate) struct ImportSummary(ObjectSubclass<imp::ImportSummary>)
        @extends adw::Bin, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl ImportSummary {
    /// Shows an import in the Log: without “Done” and how a stopped one goes
    /// on, with “Open in Files” and, when there is something to go on with,
    /// “Finish” or “Try 2 Files Again”, or why not now (D51); a stopped one
    /// whose card is not there can be abandoned (D111).
    pub(crate) fn show_in_log(&self, facts: &SummaryFacts, go_on: Option<&GoOn>) {
        let imp = self.imp();
        imp.in_log.set(true);
        self.show_facts(facts);
        let absent = go_on.and_then(|go_on| go_on.absent.as_deref());
        imp.note.set_visible(absent.is_some());
        imp.note.set_label(absent.unwrap_or_default());
        imp.note.add_css_class("dimmed");
        let abandoned =
            go_on.filter(|go_on| facts.card && go_on.absent.is_some() && go_on.try_again.is_none());
        imp.abandon_button.set_visible(abandoned.is_some());
        if let Some(go_on) = abandoned {
            // The target first: the action takes no other.
            imp.abandon_button
                .set_action_target_value(Some(&go_on.import.to_variant()));
            imp.abandon_button
                .set_action_name(Some("win.abandon-import"));
        }
        let go_on = go_on.filter(|_| absent.is_none());
        imp.resume_button.set_visible(go_on.is_some());
        if let Some(go_on) = go_on {
            imp.resume_button.set_label(&go_on_label(go_on.try_again));
            // The target first: the action it has meanwhile takes none.
            imp.resume_button.set_action_name(None);
            imp.resume_button
                .set_action_target_value(Some(&go_on.import.to_variant()));
            imp.resume_button
                .set_action_name(Some(if go_on.try_again.is_some() {
                    "win.try-import-again"
                } else {
                    "win.finish-import"
                }));
        }
        self.fit();
    }

    /// Shows the uploads of the import.
    pub(crate) fn show_uploads(&self, facts: &UploadFacts) {
        self.imp().upload_group.show(facts);
    }

    /// “Eject Card” is there while the card of the import is, “Eject
    /// iPhone” for a phone.
    pub(crate) fn show_eject(&self, shown: bool, phone: bool) {
        let imp = self.imp();
        imp.eject_button.set_visible(shown);
        imp.eject_content.set_label(&if phone {
            // Translators: a button on the summary of an import from an
            // iPhone, which unmounts its files.
            gettext("_Eject iPhone")
        } else {
            gettext("_Eject Card")
        });
        self.fit();
    }

    /// The gate is next to the column only where both fit with the buttons
    /// in one line; the column is as wide as they need.
    fn fit(&self) {
        let imp = self.imp();
        let (_, buttons, _, _) = imp.buttons.measure(gtk::Orientation::Horizontal, -1);
        let (column, both, least) = widths(buttons);
        // At their full width: a clamp narrows its child before that.
        for (clamp, width) in [(&imp.column_clamp, column), (&imp.both_clamp, both)] {
            clamp.set_maximum_size(width);
            clamp.set_tightening_threshold(width);
        }
        let narrower = adw::BreakpointCondition::new_length(
            adw::BreakpointConditionLengthType::MaxWidth,
            f64::from(least - 1),
            adw::LengthUnit::Px,
        );
        imp.narrow.set_condition(Some(&narrower));
    }

    /// The gate is next to the column of the summary, or under it.
    fn place_gate(&self, column: i32, row: i32) {
        let imp = self.imp();
        let layout = imp.columns.layout_manager();
        let child = layout.map(|layout| layout.layout_child(&*imp.gate_clamp));
        if let Some(child) = child.and_downcast::<gtk::GridLayoutChild>() {
            child.set_column(column);
            child.set_row(row);
        }
    }

    /// Shows the gate of the deletion from the card; none for a folder, and
    /// until it is known. In the Log an import whose files were deleted says
    /// only when.
    pub(crate) fn show_gate(&self, facts: Option<&GateFacts>) {
        let imp = self.imp();
        let deleted = facts
            .filter(|_| imp.in_log.get())
            .and_then(|facts| Some((facts.look.deleted_at?, &facts.look.gate)));
        let stay = match deleted {
            Some((_, Gate::Done { stay, .. })) => *stay,
            _ => 0,
        };
        let only_label = matches!(deleted, Some((_, Gate::Done { .. })));
        imp.deleted_label.set_visible(only_label);
        if let Some((at, _)) = deleted {
            imp.deleted_label.set_label(&deleted_at_text(at));
        }
        imp.stay_label.set_visible(stay > 0);
        imp.stay_label.set_label(&stay_text(stay));
        match facts.filter(|_| !only_label) {
            Some(facts) => imp.gate_card.show(facts),
            None => imp.gate_card.set_visible(false),
        }
    }

    /// “Cancel” of a deletion under way gets the keyboard focus.
    pub(crate) fn focus_gate(&self) {
        self.imp().gate_card.focus_cancel();
    }

    /// The buttons of the gate are about to change: the keyboard focus goes
    /// to another one when it was there, or nowhere.
    pub(crate) fn leave_gate(&self) {
        let gate = &self.imp().gate_card;
        let focus = self.root().map(|root| root.focus());
        if self.is_mapped() && focus.is_some_and(|f| f.is_none_or(|f| f.is_ancestor(&**gate))) {
            self.focus_next();
        }
    }

    /// The card of the gate (debug builds, for the tour).
    #[cfg(debug_assertions)]
    pub(crate) fn gate_card(&self) -> GateCard {
        self.imp().gate_card.clone()
    }

    /// What was deleted from the card and what stays, when the Log says it
    /// (debug builds, for the tour).
    #[cfg(debug_assertions)]
    pub(crate) fn deleted_texts(&self) -> Vec<String> {
        let imp = self.imp();
        [&imp.deleted_label, &imp.stay_label]
            .into_iter()
            .filter(|label| label.is_visible())
            .map(|label| label.label().to_string())
            .collect()
    }

    /// What stands in the place of the gate for an iPhone, when it is shown
    /// (debug builds, for the tour).
    #[cfg(debug_assertions)]
    pub(crate) fn phone_text(&self) -> Option<String> {
        let label = &self.imp().phone_label;
        label.is_visible().then(|| label.label().to_string())
    }

    /// The label of the button that ejects (debug builds, for the tour).
    #[cfg(debug_assertions)]
    pub(crate) fn eject_text(&self) -> String {
        self.imp().eject_content.label().to_string()
    }

    pub(crate) fn show_facts(&self, facts: &SummaryFacts) {
        let imp = self.imp();
        let outcome = &facts.outcome;
        self.show_photos(&facts.files, &facts.root, &facts.details.destination);
        imp.headline.set_label(&headline_text(outcome));
        // In the place of the gate, which an iPhone has not.
        imp.phone_label.set_visible(facts.phone);
        imp.phone_label.set_label(&no_deletion_text());
        // How a stopped import goes on is said where it can go on.
        let note = note_text(outcome, &facts.details.source, (facts.card, facts.phone))
            .filter(|_| !imp.in_log.get());
        imp.note.set_visible(note.is_some());
        for class in ["warning", "dimmed"] {
            imp.note.remove_css_class(class);
        }
        if let Some((text, warning)) = note {
            imp.note.set_label(&text);
            imp.note
                .add_css_class(if warning { "warning" } else { "dimmed" });
        }
        imp.resume_button
            .set_visible(outcome.interrupted && !imp.in_log.get());
        imp.done_button.set_visible(!imp.in_log.get());
        imp.resume_button.set_label(&resume_label(outcome));
        if outcome.interrupted {
            imp.done_button.remove_css_class("suggested-action");
        } else {
            imp.done_button.add_css_class("suggested-action");
        }
        self.show_details(outcome, &facts.details);
        let numbers = numbers_text(outcome);
        imp.numbers_line.set_visible(numbers.is_some());
        imp.numbers_line.set_label(numbers.as_deref().unwrap_or(""));
        let clocks: Vec<String> = (facts.clocks.iter())
            .map(|(camera, by)| shift_text(camera, *by))
            .collect();
        imp.clocks_label.set_visible(!clocks.is_empty());
        imp.clocks_label.set_label(&clocks.join("\n"));

        let card = facts.card && !facts.phone;
        let problems = problems(&facts.files, outcome, card, imp.in_log.get());
        for (group, box_, list) in [
            (Group::Errors, &imp.errors_group, &imp.errors_list),
            (Group::Warnings, &imp.warnings_group, &imp.warnings_list),
            (Group::Skipped, &imp.skipped_group, &imp.skipped_list),
            (Group::Abandoned, &imp.abandoned_group, &imp.abandoned_list),
        ] {
            list.remove_all();
            let mut any = false;
            for problem in problems.iter().filter(|p| p.group == group) {
                list.append(&problem_row(problem));
                any = true;
            }
            box_.set_visible(any);
        }
        self.fit();
    }

    /// Up to [`PHOTOS`] of the files copied, spread over the import: their
    /// thumbnails from the cache, or made from their copies in `destination`
    /// (D45). None is read from the card.
    fn show_photos(&self, files: &[FileRecord], root: &Path, destination: &Path) {
        let imp = self.imp();
        while let Some(child) = imp.thumbs.first_child() {
            imp.thumbs.remove(&child);
        }

        let copied: Vec<&FileRecord> = files.iter().filter(|f| f.state.has_copy()).collect();
        let picked = spread(&copied, PHOTOS);
        imp.thumbs.set_visible(!picked.is_empty());
        for file in picked {
            let photo = Preview::default();
            photo.set_natural_width(104);
            photo.show(file, root, destination.join(&file.target_path));
            imp.thumbs.append(&photo);
        }
    }

    /// The line under the headline: its parts go to the next line whole,
    /// and the destination, when it is too long for a line, is cut in the
    /// middle, the whole path in its tooltip.
    fn show_details(&self, outcome: &Outcome, details: &SummaryDetails) {
        let imp = self.imp();
        while let Some(child) = imp.details.first_child() {
            imp.details.remove(&child);
        }
        let (parts, destination) = details_parts(outcome, details);
        for (index, part) in parts.into_iter().enumerate() {
            let label = gtk::Label::builder()
                .label(part)
                .css_classes(["dimmed"])
                .build();
            if index == destination {
                label.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
                let full = portal::host_path(&details.destination)
                    .display()
                    .to_string();
                label.set_tooltip_text(Some(&full));
            }
            imp.details.append(&label);
        }
    }

    /// Gives the keyboard focus to what comes next: finishing a stopped
    /// import, or leaving the summary.
    pub(crate) fn focus_next(&self) {
        let imp = self.imp();
        if imp.resume_button.is_visible() {
            imp.resume_button.grab_focus();
        } else if imp.in_log.get() {
            imp.open_button.grab_focus();
        } else {
            imp.done_button.grab_focus();
        }
    }

    /// The button that leaves the summary (debug builds, for the tour).
    #[cfg(debug_assertions)]
    pub(crate) fn done_button(&self) -> gtk::Button {
        self.imp().done_button.clone()
    }

    /// The button that finishes a stopped import (debug builds, for the
    /// tour).
    #[cfg(debug_assertions)]
    pub(crate) fn resume_button(&self) -> gtk::Button {
        self.imp().resume_button.clone()
    }

    /// The line under the headline, when it is shown (debug builds, for
    /// the tour).
    #[cfg(debug_assertions)]
    pub(crate) fn note(&self) -> Option<String> {
        let note = &self.imp().note;
        note.is_visible().then(|| note.label().to_string())
    }

    /// The photos of the import with a picture and the line of numbers
    /// (debug builds, for the tour).
    #[cfg(debug_assertions)]
    pub(crate) fn photos_and_numbers(&self) -> (usize, Option<String>) {
        let imp = self.imp();
        let photos = std::iter::successors(imp.thumbs.first_child(), gtk::Widget::next_sibling)
            .filter(|w| {
                w.downcast_ref::<Preview>()
                    .is_some_and(Preview::has_picture)
            })
            .count();
        let line = &imp.numbers_line;
        (photos, line.is_visible().then(|| line.label().to_string()))
    }

    /// Shows the photos of `files` as after their import (debug builds,
    /// for the tour).
    #[cfg(debug_assertions)]
    pub(crate) fn show_photos_of(&self, files: &[FileRecord], root: &Path, destination: &Path) {
        self.show_photos(files, root, destination);
    }

    /// The width and the height of each photo, as laid out last (debug
    /// builds, for the tour).
    #[cfg(debug_assertions)]
    pub(crate) fn photo_sizes(&self) -> Vec<(i32, i32)> {
        std::iter::successors(self.imp().thumbs.first_child(), gtk::Widget::next_sibling)
            .map(|w| (w.width(), w.height()))
            .collect()
    }

    /// The tooltip of the destination in the line under the headline, and
    /// whether that part stays on one line (debug builds, for the tour).
    #[cfg(debug_assertions)]
    pub(crate) fn destination_part(&self) -> Option<(String, bool)> {
        std::iter::successors(self.imp().details.first_child(), gtk::Widget::next_sibling)
            .filter_map(|w| w.downcast::<gtk::Label>().ok())
            .find_map(|label| {
                let tooltip = label.tooltip_text()?;
                Some((tooltip.to_string(), label.layout().line_count() == 1))
            })
    }

    /// The headline now (debug builds, for the tour).
    #[cfg(debug_assertions)]
    pub(crate) fn headline(&self) -> String {
        self.imp().headline.label().to_string()
    }
}

/// The widths of the column with buttons this wide in one line, of both the
/// column and the gate, and the least of the summary for both.
fn widths(buttons: i32) -> (i32, i32, i32) {
    let column = buttons.max(COLUMN);
    let both = column + BETWEEN + GATE;
    (column, both, both + MARGINS)
}

/// The row of a file with a problem.
fn problem_row(problem: &Problem) -> adw::ActionRow {
    let (icon, class) = match problem.group {
        Group::Skipped | Group::Abandoned => ("action-unavailable-symbolic", "dimmed"),
        Group::Errors | Group::Warnings => ("dialog-warning-symbolic", "warning"),
    };
    let detail = problem.detail.as_deref();
    super::marked_row(&problem.name, &problem.text, detail, icon, class)
}

/// At most `most` of `items`, evenly spread from the first to the last.
fn spread<T: Clone>(items: &[T], most: usize) -> Vec<T> {
    if items.len() <= most || most < 2 {
        return items.iter().take(most).cloned().collect();
    }
    (0..most)
        .map(|i| items[i * (items.len() - 1) / (most - 1)].clone())
        .collect()
}

/// The numbers the headline and the lists below do not say already: the
/// files left are in the headline, errors and warnings in the lists, so
/// only the files that were on the disk already, when there are some.
fn numbers_text(outcome: &Outcome) -> Option<String> {
    // “5 Files Already on Disk” says them itself.
    let only_on_disk =
        outcome.pending == 0 && outcome.errors == 0 && outcome.verified == outcome.duplicates;
    (outcome.duplicates > 0 && !only_on_disk).then(|| {
        // Translators: files found at the destination already.
        ngettext(
            "{n} already on disk",
            "{n} already on disk",
            count(outcome.duplicates),
        )
        .replace("{n}", &outcome.duplicates.to_string())
    })
}

/// The headline says the import went well: nothing failed or was left.
fn went_well(outcome: &Outcome) -> bool {
    outcome.pending == 0 && outcome.errors == 0 && outcome.verified > outcome.duplicates
}

/// “Copied and verified · LUMIX → ~/Pictures · 511 MB · 29 s” after an
/// import that went well, otherwise from “LUMIX →” on: parts that go to
/// the next line whole. The one that is the destination comes back as
/// its index.
fn details_parts(outcome: &Outcome, details: &SummaryDetails) -> (Vec<String>, usize) {
    let mut parts = Vec::new();
    if went_well(outcome) {
        // Translators: the start of the line under “60 Files Imported”.
        parts.push(format!("{} ·", gettext("Copied and verified")));
    }
    parts.push(format!("{} →", details.source));
    let destination = parts.len();
    parts.push(format!("{} ·", details.shown_destination));
    // In one part: the time is never a line of its own.
    parts.push(match &details.time {
        Some(time) => format!("{} · {time}", details.size),
        None => details.size.clone(),
    });
    (parts, destination)
}

/// “Deleted from the card on November 30, 18:03”.
fn deleted_at_text(unix: i64) -> String {
    // Translators: of the files of an import; {date} is a day and a time.
    gettext("Deleted from the card on {date}").replace("{date}", &day_and_time(unix))
}

/// “140 Files Imported”, or what went wrong: how many of how many when
/// some could not be copied (D44).
fn headline_text(outcome: &Outcome) -> String {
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
    ngettext("{n} File Imported", "{n} Files Imported", count(copied))
        .replace("{n}", &copied.to_string())
}

/// The line under the headline, and whether it warns: why a stopped import
/// stopped and how it goes on. The line of numbers says the rest.
fn note_text(
    outcome: &Outcome,
    source: &str,
    (card, phone): (bool, bool),
) -> Option<(String, bool)> {
    if outcome.pending == 0 {
        return None;
    }
    match &outcome.stopped {
        Some(Stop::NoSpace) => {
            let text = gettext(
                // Translators: on a stopped import.
                "The disk ran out of space. Free up some space and choose “Finish the Import”.",
            );
            return Some((text, true));
        }
        Some(Stop::Refused(reason)) => {
            let text = gettext(
                // Translators: on a stopped import; {reason} is what the system said.
                "Cannot write to the destination: {reason}. Once it can be written to again, choose “Finish the Import”.",
            );
            return Some((text.replace("{reason}", &system_said(reason)), true));
        }
        Some(Stop::CardGone) | None => {}
    }
    let text = match (outcome.card_gone(), card) {
        (true, _) if phone => gettext(
            // Translators: on a stopped import; {source} is the name of an iPhone.
            "{source} was disconnected. Connect and unlock it, then choose “Finish the Import”.",
        ),
        (false, _) if phone => {
            gettext("The import can be finished now or after connecting the iPhone again.")
        }
        (true, true) => {
            gettext("Card {source} was removed. Put it back and choose “Finish the Import”.")
        }
        (true, false) => gettext(
            "Folder {source} is no longer available. When it is back, choose “Finish the Import”.",
        ),
        (false, true) => gettext("The import can be finished now or after putting the card back."),
        (false, false) => gettext("The import can be finished now or later."),
    };
    Some((text.replace("{source}", source), outcome.card_gone()))
}

/// What stands in the place of the gate for an iPhone (D96).
fn no_deletion_text() -> String {
    // Translators: on the summary of an import from an iPhone, where the
    // summary of an import from a card offers to delete its files.
    gettext("Nothing is deleted from an iPhone.")
}

/// What a screen reader is told when an import ends: how many files were
/// copied and verified, or why it stopped and how it goes on.
pub(crate) fn end_announcement(outcome: &Outcome, source: &str, kind: (bool, bool)) -> String {
    if let Some((note, _)) = note_text(outcome, source, kind) {
        return gettext(
            // Translators: told to a screen reader; {reason} is a sentence of the summary.
            "The import stopped: {reason}",
        )
        .replace("{reason}", &note);
    }
    if outcome.errors > 0 {
        return format!("{}: {}", window_title(outcome), headline_text(outcome));
    }
    let copied = outcome.verified - outcome.duplicates;
    let finished = ngettext(
        // Translators: told to a screen reader when an import ends.
        "Import finished: {n} file copied and verified",
        "Import finished: {n} files copied and verified",
        count(copied),
    )
    .replace("{n}", &copied.to_string());
    match warnings_text(outcome) {
        Some(warnings) => format!("{finished}. {warnings}"),
        None => finished,
    }
}

/// “2 files have a warning”, when some have.
fn warnings_text(outcome: &Outcome) -> Option<String> {
    (outcome.warnings > 0).then(|| {
        ngettext(
            "{n} file has a warning",
            "{n} files have a warning",
            count(outcome.warnings),
        )
        .replace("{n}", &outcome.warnings.to_string())
    })
}

/// The title of the window over the summary, which says what its headline
/// says: stopped only when the source is gone or files are left to copy,
/// finished with errors when only errors are left, even errors to try
/// again.
pub(super) fn window_title(outcome: &Outcome) -> String {
    if outcome.pending > 0 || outcome.card_gone() {
        gettext("Import Stopped")
    } else if outcome.errors > 0 {
        // Translators: the title of the window, short enough for a phone.
        gettext("Finished With Errors")
    } else {
        gettext("Import Finished")
    }
}

/// The title and text of the notification of an import that ended: how many
/// files of which source, with what else there is to know, or that it
/// stopped or had errors (PLAN.md 4.10).
pub(super) fn notification(outcome: &Outcome, source: &str) -> (String, Option<String>) {
    if outcome.pending > 0 || outcome.errors > 0 || outcome.card_gone() {
        return (window_title(outcome), Some(headline_text(outcome)));
    }
    let copied = outcome.verified - outcome.duplicates;
    let title = if copied == 0 {
        headline_text(outcome)
    } else {
        ngettext(
            // Translators: the title of a notification.
            "{n} file imported from {source}",
            "{n} files imported from {source}",
            count(copied),
        )
        .replace("{n}", &copied.to_string())
        .replace("{source}", source)
    };
    let parts: Vec<String> = (numbers_text(outcome).into_iter())
        .chain(warnings_text(outcome))
        .collect();
    (title, (!parts.is_empty()).then(|| parts.join(" · ")))
}

/// “Finish the Import”, or “Try 47 Files Again” when only the files the
/// card did not give are left (D43).
fn resume_label(outcome: &Outcome) -> String {
    if outcome.pending > 0 || outcome.to_try_again == 0 {
        return gettext("_Finish the Import");
    }
    try_again_label(outcome.to_try_again as u64)
}

/// “Finish”, or “Try 2 Files Again”, of an import in the Log.
pub(super) fn go_on_label(try_again: Option<u64>) -> String {
    // Translators: the button of a stopped import in the Log.
    try_again.map_or_else(|| gettext("_Finish"), try_again_label)
}

fn try_again_label(files: u64) -> String {
    ngettext("_Try {n} File Again", "_Try {n} Files Again", count(files))
        .replace("{n}", &files.to_string())
}

/// The list of a file with `issue`.
fn group_of(state: FileState, issue: &str) -> Group {
    if state.has_copy() {
        return Group::Warnings;
    }
    match issue {
        ISSUE_EMPTY | ISSUE_NAME => Group::Skipped,
        ISSUE_CHANGED | ISSUE_ABANDONED => Group::Abandoned,
        _ => Group::Errors,
    }
}

/// The files to name on the screen, with why: those that failed, copies
/// with something not right and copies not finished. A file left only
/// because the import stopped is in the number left.
///
/// The files left when the import was ended are one row after an import,
/// there may be many; the Log has a row for each.
fn problems(
    files: &[FileRecord],
    outcome: &Outcome,
    card: bool,
    each_abandoned: bool,
) -> Vec<Problem> {
    let abandoned = files
        .iter()
        .filter(|f| !each_abandoned && f.error.as_deref() == Some(ISSUE_ABANDONED))
        .count();
    let mut found: Vec<Problem> = files
        .iter()
        .filter(|f| match f.state {
            FileState::Pending | FileState::Copied => {
                f.error.as_deref().is_some_and(|e| e.starts_with("sidecar"))
            }
            _ => f.error.is_some(),
        })
        .filter(|f| each_abandoned || f.error.as_deref() != Some(ISSUE_ABANDONED))
        .map(|f| {
            let issue = f.error.as_deref().unwrap_or("");
            let (text, detail) = issue_text(issue, card);
            Problem {
                group: group_of(f.state, issue),
                name: f.name().to_owned(),
                text,
                detail,
            }
        })
        .collect();
    if abandoned > 0 {
        let count = count(abandoned);
        found.push(Problem {
            group: Group::Abandoned,
            name: ngettext("{n} file", "{n} files", count).replace("{n}", &abandoned.to_string()),
            text: issue_text(ISSUE_ABANDONED, card).0,
            detail: None,
        });
    }
    found.extend(away_from_pair(files));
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

/// The file of a pair written under another name than the copy of the
/// other file, which was on disk already: another file had the name next
/// to that copy (D33, D46). It says where the file went.
fn away_from_pair(files: &[FileRecord]) -> Vec<Problem> {
    let (on_disk, written): (Vec<&FileRecord>, Vec<&FileRecord>) = (files.iter())
        .filter(|f| f.state.has_copy())
        .partition(|f| f.duplicate);
    let on_disk: HashMap<u64, &FileRecord> = on_disk.into_iter().map(|f| (f.shot, f)).collect();
    let mut found = Vec::new();
    for file in written {
        let Some(on_disk) = on_disk.get(&file.shot) else {
            continue;
        };
        let stem = |path: &str| Path::new(path).with_extension("");
        if stem(&file.target_path) == stem(&on_disk.target_path) {
            continue;
        }
        // Translators: of a file of a RAW+JPEG pair whose other file was on
        // disk already; {name} is the name of that other file, {path} where
        // this one went in the destination folder.
        let text = gettext("Another file has this name next to {name}; saved as {path}")
            .replace("{name}", file_name(&on_disk.target_path))
            .replace("{path}", &file.target_path);
        found.push(Problem {
            group: Group::Warnings,
            name: file.name().to_owned(),
            text,
            detail: None,
        });
    }
    found
}

/// What the log says of a file, plainly, and the error of the system
/// behind it, if there is one (D44); of a file on a card or elsewhere.
pub(super) fn issue_text(issue: &str, card: bool) -> (String, Option<String>) {
    let (code, detail) = match issue.split_once(": ") {
        Some((code, detail)) => (code, Some(system_said(&detail))),
        None => (issue, None),
    };
    let text = match (code, card) {
        ("source" | "unreadable", true) => gettext("The file could not be read from the card"),
        ("source" | "unreadable", false) => gettext("The file could not be read"),
        ("sidecar", _) => gettext("The XMP file could not be written"),
        // An empty one in the way, left by a power cut: what to do.
        ("sidecar_empty", _) => {
            let path = portal::host_path(Path::new(&detail.unwrap_or_default()));
            let path = path.display().to_string();
            // Translators: {path} is the path of an empty XMP file.
            let text = gettext("Remove the empty XMP file {path}, then finish the import");
            return (text.replace("{path}", &path), None);
        }
        ("target", _) => gettext("The copy could not be written"),
        // Translators: of a file on a card, usually a sign of a damaged card.
        (ISSUE_EMPTY, true) => gettext("The file has 0 bytes on the card"),
        (ISSUE_EMPTY, false) => gettext("The file has 0 bytes"),
        (ISSUE_NAME, _) => gettext("The name is not in UTF-8"),
        (ISSUE_CHANGED, true) => gettext("The file on the card is gone or changed"),
        (ISSUE_CHANGED, false) => gettext("The file is gone or changed"),
        // Translators: of a file left when an import was ended.
        (ISSUE_ABANDONED, _) => gettext("Not copied: the rest was abandoned"),
        (ISSUE_NO_SPACE, _) => gettext("The disk ran out of space"),
        (ISSUE_MISMATCH, true) => gettext("The copy differed from the card twice"),
        (ISSUE_MISMATCH, false) => gettext("The copy differed from the original twice"),
        (ISSUE_TARGET_EXISTS, _) => gettext("A file with this name appeared"),
        (ISSUE_CANNOT_KEEP, _) => {
            gettext("The destination cannot keep files from being overwritten")
        }
        (ISSUE_TIME, _) => gettext("The disk did not keep the time of the file"),
        (COPY_CHANGED, _) => gettext("The copy changed since the import"),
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
        assert_eq!(headline_text(&outcome(5, 0, 0)), "5 Files Imported");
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
            issue_text("no_space", true),
            ("The disk ran out of space".to_owned(), None)
        );
        assert_eq!(
            issue_text("source: Input/output error (os error 5)", true),
            (
                "The file could not be read from the card".to_owned(),
                Some("Input/output error".to_owned())
            )
        );
    }

    #[test]
    fn the_title_of_the_window_says_what_the_headline_says() {
        let mut to_try = outcome(19, 0, 0);
        to_try.interrupted = true;
        to_try.errors = 1;
        to_try.to_try_again = 1;
        assert_eq!(window_title(&to_try), "Finished With Errors");
        assert_eq!(headline_text(&to_try), "Copied 19 of 20 Files");
        let stopped = outcome(26, 0, 284);
        assert_eq!(window_title(&stopped), "Import Stopped");
        assert!(headline_text(&stopped).starts_with("Import Stopped"));
        assert_eq!(window_title(&outcome(5, 0, 0)), "Import Finished");
    }

    #[test]
    fn an_empty_sidecar_in_the_way_is_named_with_what_to_do() {
        let (text, detail) = issue_text("sidecar_empty: /home/a/Obrazy/2026/P1.JPG.xmp", true);
        assert_eq!(
            text,
            "Remove the empty XMP file /home/a/Obrazy/2026/P1.JPG.xmp, then finish the import"
        );
        assert_eq!(detail, None);
    }

    #[test]
    fn a_folder_is_not_called_a_card() {
        for issue in [
            "source: x",
            "unreadable: x",
            "empty",
            "source_changed",
            "mismatch",
        ] {
            let text = issue_text(issue, false).0;
            assert!(!text.contains("card"), "{issue}: {text}");
        }
        let mut gone = outcome(3, 0, 5);
        gone.stopped = Some(Stop::CardGone);
        let (text, _) = note_text(&gone, "Zdjęcia", (false, false)).unwrap();
        assert!(
            text.starts_with("Folder Zdjęcia is no longer available"),
            "{text}"
        );
    }

    #[test]
    fn an_iphone_is_not_called_a_card() {
        let note = |outcome: &Outcome| note_text(outcome, "iPhone (Ala)", (true, true)).unwrap().0;
        let mut stopped = outcome(3, 0, 5);
        assert_eq!(
            note(&stopped),
            "The import can be finished now or after connecting the iPhone again."
        );
        stopped.stopped = Some(Stop::CardGone);
        assert_eq!(
            note(&stopped),
            "iPhone (Ala) was disconnected. Connect and unlock it, then choose “Finish the Import”."
        );
    }

    #[test]
    fn the_headline_tells_the_files_that_could_not_be_copied() {
        let mut ended = outcome(263, 0, 0);
        ended.errors = 47;
        assert_eq!(headline_text(&ended), "Copied 263 of 310 Files");
        assert_eq!(note_text(&ended, "LUMIX", (true, false)), None);
        assert_eq!(numbers_text(&ended), None, "the list says the errors");
        let mut pulled = outcome(26, 0, 284);
        pulled.stopped = Some(Stop::CardGone);
        assert_eq!(headline_text(&pulled), "Import Stopped: 284 Files Left");
        assert_eq!(
            note_text(&pulled, "LUMIX", (true, false)),
            Some((
                "Card LUMIX was removed. Put it back and choose “Finish the Import”.".to_owned(),
                true
            ))
        );
        assert_eq!(note_text(&outcome(5, 0, 0), "LUMIX", (true, false)), None);
    }

    #[test]
    fn a_full_disk_is_said_with_how_to_go_on() {
        let mut full = outcome(3, 0, 5);
        full.stopped = Some(Stop::NoSpace);
        assert_eq!(
            note_text(&full, "LUMIX", (true, false)),
            Some((
                "The disk ran out of space. Free up some space and choose “Finish the Import”."
                    .to_owned(),
                true
            ))
        );
    }

    #[test]
    fn a_destination_that_takes_no_copies_is_said_with_why() {
        let mut refused = outcome(0, 0, 8);
        refused.stopped = Some(Stop::Refused("Permission denied (os error 13)".to_owned()));
        assert_eq!(
            note_text(&refused, "LUMIX", (true, false)),
            Some((
                "Cannot write to the destination: Permission denied. Once it can be written to again, choose “Finish the Import”.".to_owned(),
                true
            ))
        );
    }

    #[test]
    fn the_line_of_numbers_says_only_what_nothing_else_says() {
        assert_eq!(numbers_text(&outcome(310, 0, 0)), None);
        let mut stopped = outcome(26, 3, 237);
        stopped.errors = 1;
        stopped.warnings = 2;
        // The files left are in the headline, the rest in the lists.
        assert_eq!(numbers_text(&stopped).as_deref(), Some("3 already on disk"));
        stopped.duplicates = 0;
        assert_eq!(numbers_text(&stopped), None);
        // “5 Files Already on Disk” says them already.
        assert_eq!(numbers_text(&outcome(5, 5, 0)), None);
        assert_eq!(
            numbers_text(&outcome(8, 3, 0)).as_deref(),
            Some("3 already on disk")
        );
    }

    #[test]
    fn an_import_that_went_well_says_so_shortly() {
        let well = outcome(60, 0, 0);
        assert_eq!(headline_text(&well), "60 Files Imported");
        let details = SummaryDetails {
            source: "LUMIX".to_owned(),
            destination: PathBuf::from("/home/a/Pictures"),
            shown_destination: "~/Pictures".to_owned(),
            size: "511 MB".to_owned(),
            time: Some("29 s".to_owned()),
        };
        assert_eq!(
            details_parts(&well, &details),
            (
                vec![
                    "Copied and verified ·".to_owned(),
                    "LUMIX →".to_owned(),
                    "~/Pictures ·".to_owned(),
                    "511 MB · 29 s".to_owned(),
                ],
                2
            )
        );
        let mut errors = outcome(19, 0, 0);
        errors.errors = 1;
        assert_eq!(details_parts(&errors, &details).0[0], "LUMIX →");
    }

    #[test]
    fn a_screen_reader_is_told_of_errors_and_warnings() {
        let told = |outcome: &Outcome| end_announcement(outcome, "LUMIX", (true, false));
        let mut ended = outcome(8, 3, 0);
        assert_eq!(told(&ended), "Import finished: 5 files copied and verified");
        ended.warnings = 2;
        assert_eq!(
            told(&ended),
            "Import finished: 5 files copied and verified. 2 files have a warning"
        );
        ended.errors = 1;
        assert_eq!(told(&ended), "Finished With Errors: Copied 8 of 9 Files");
    }

    /// What a notification says: the files, and what else, or what went
    /// wrong.
    #[test]
    fn a_notification_tells_how_an_import_ended() {
        let told = |outcome: &Outcome| notification(outcome, "LUMIX");
        let title = |text: &str| (text.to_owned(), None);
        assert_eq!(
            told(&outcome(140, 0, 0)),
            title("140 files imported from LUMIX")
        );
        let mut some = outcome(8, 3, 0);
        some.warnings = 2;
        let body = "3 already on disk · 2 files have a warning".to_owned();
        assert_eq!(
            told(&some),
            ("5 files imported from LUMIX".to_owned(), Some(body))
        );
        assert_eq!(told(&outcome(5, 5, 0)), title("5 Files Already on Disk"));
        let mut failed = outcome(138, 0, 0);
        failed.errors = 2;
        let body = "Copied 138 of 140 Files".to_owned();
        assert_eq!(
            told(&failed),
            ("Finished With Errors".to_owned(), Some(body))
        );
        let mut pulled = outcome(26, 0, 284);
        pulled.stopped = Some(Stop::CardGone);
        let body = "Import Stopped: 284 Files Left".to_owned();
        assert_eq!(told(&pulled), ("Import Stopped".to_owned(), Some(body)));
    }

    /// The gate is next to the column only when the buttons fit in a line.
    #[test]
    fn the_column_is_as_wide_as_its_buttons_need() {
        assert_eq!(widths(120), (560, 968, 992));
        assert_eq!(widths(560), (560, 968, 992));
        assert_eq!(widths(640), (640, 1048, 1072));
    }

    #[test]
    fn the_photos_are_spread_over_the_import() {
        let files: Vec<usize> = (0..310).collect();
        assert_eq!(spread(&files, 5), [0, 77, 154, 231, 309]);
        assert_eq!(spread(&files[..3], 5), [0, 1, 2]);
        assert!(spread(&files[..0], 5).is_empty());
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
            file(FileState::Error, Some("name")),
            file(FileState::Error, Some("source_changed")),
            file(FileState::Error, Some("abandoned")),
            file(
                FileState::Pending,
                Some("sidecar: cannot write the copy: x"),
            ),
            file(FileState::Pending, None),
            file(FileState::Verified, None),
        ];
        let groups: Vec<Group> = problems(&files, &Outcome::default(), true, false)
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
                Group::Abandoned,
                Group::Errors,
                Group::Abandoned,
            ]
        );
    }

    /// The Log names each file left when the import was ended, the summary
    /// says how many there are (D50).
    #[test]
    fn the_files_left_by_an_ended_import_are_one_row_or_one_each_in_the_log() {
        let files = [
            file(FileState::Verified, None),
            file(FileState::Error, Some("abandoned")),
            file(FileState::Error, Some("abandoned")),
        ];
        let rows = |each| -> Vec<(Group, String)> {
            problems(&files, &Outcome::default(), true, each)
                .into_iter()
                .map(|p| (p.group, p.name))
                .collect()
        };
        assert_eq!(rows(false), [(Group::Abandoned, "2 files".to_owned())]);
        let each = (Group::Abandoned, "P1.JPG".to_owned());
        assert_eq!(rows(true), [each.clone(), each]);
    }

    /// An import not over, in the Log, has no time it took (D50).
    #[test]
    fn the_line_of_an_import_not_over_has_no_time() {
        let stopped = Outcome {
            interrupted: true,
            ..outcome(3, 0, 2)
        };
        let details = SummaryDetails {
            source: "LUMIX".to_owned(),
            destination: PathBuf::from("/home/a/Pictures"),
            shown_destination: "~/Pictures".to_owned(),
            size: "511 MB".to_owned(),
            time: None,
        };
        assert_eq!(
            details_parts(&stopped, &details).0,
            ["LUMIX →", "~/Pictures ·", "511 MB"]
        );
    }

    /// The RAW file of a pair whose JPEG was on disk under another name
    /// went where the pattern says: the summary tells where (D46).
    #[test]
    fn a_file_of_a_pair_not_next_to_the_copy_of_the_other_says_where_it_went() {
        let pair = |id: i64, shot, source: &str, target: &str, duplicate| FileRecord {
            id,
            shot,
            source_path: format!("DCIM/100/{source}"),
            target_path: target.to_owned(),
            duplicate,
            ..file(FileState::Verified, None)
        };
        let files = [
            pair(1, 0, "P1.JPG", "2024/IMG_0001.JPG", true),
            pair(2, 0, "P1.RW2", "2026/2026-10-25/P1.RW2", false),
            // Next to its copy, and a pair written whole.
            pair(3, 1, "P2.JPG", "2024/IMG_0002.JPG", true),
            pair(4, 1, "P2.RW2", "2024/IMG_0002.RW2", false),
            pair(5, 2, "P3.JPG", "2026/2026-10-25/P3.JPG", false),
            pair(6, 2, "P3.RW2", "2026/2026-10-25/P3.RW2", false),
            // Both written, one with a suffix: nothing was on disk to go to.
            pair(7, 3, "P4.JPG", "2026/2026-10-25/P4-1.JPG", false),
            pair(8, 3, "P4.RW2", "2026/2026-10-25/P4.RW2", false),
        ];
        let found: Vec<(Group, String, String)> =
            problems(&files, &Outcome::default(), true, false)
                .into_iter()
                .map(|p| (p.group, p.name, p.text))
                .collect();
        assert_eq!(
            found,
            [(
                Group::Warnings,
                "P1.RW2".to_owned(),
                "Another file has this name next to IMG_0001.JPG; saved as 2026/2026-10-25/P1.RW2"
                    .to_owned()
            )]
        );
    }
}
