// SPDX-License-Identifier: GPL-3.0-or-later

//! The card of the gate (D56, D57; docs/makiety/README.md, 09): whether the
//! files of an import can be deleted from its card and why not, how far a
//! deletion got, and what it left. It is on the summary of an import and on
//! its details in the Log.

use std::cell::RefCell;
use std::io;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::{gettext, ngettext};
use gtk::glib;

use crate::db::file_name;
use crate::deletion::Why;
use crate::deletion::gate::{Gate, Unmet};
use crate::deletion::look::Look;
use crate::immich::ImmichError;
use crate::immich::keyring::KeyringError;
use crate::ui::count;
use crate::ui::immich_text::{detail, error_texts, keyring_texts};
use crate::ui::smooth_bar::SmoothBar;
use crate::ui::{database_said, system_said};

/// Why the last deletion of an import stopped, of what can change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Stopped {
    Cancelled,
    CardRemoved,
    /// The copy of this name is not in its place.
    CopyAway(String),
    /// This copy could not be read, with the error of the system.
    CopyUnreadable(String, String),
    CardReadOnly,
    /// The card does not let a file go.
    Card(String),
    /// What was deleted could not be written down.
    Database(String),
    /// The Immich server did not say whether it has the files (D87).
    Server(ImmichError),
    /// There is no key to ask it with.
    NoKey,
    /// The keyring did not give the key.
    Keyring(KeyringError),
}

impl Stopped {
    /// None for a copy that changed: the database keeps that.
    pub(crate) fn of(why: &Why) -> Option<Self> {
        let name = |copy: &std::path::Path| file_name(&copy.to_string_lossy()).to_owned();
        Some(match why {
            Why::Cancelled => Self::Cancelled,
            Why::CardRemoved => Self::CardRemoved,
            Why::CopyChanged(_) => return None,
            Why::CopyAway(copy) => Self::CopyAway(name(copy)),
            Why::CopyUnreadable(copy, e) => Self::CopyUnreadable(name(copy), e.to_string()),
            Why::Card(e) if e.kind() == io::ErrorKind::ReadOnlyFilesystem => Self::CardReadOnly,
            Why::Card(e) => Self::Card(e.to_string()),
            Why::Database(e) => Self::Database(database_said(e)),
        })
    }

    /// It still says how things are: with the card or the copy back, the
    /// gate says it.
    fn holds(&self, gate: &Gate) -> bool {
        let unmet = |is: fn(&Unmet) -> bool| match gate {
            Gate::Closed(unmet) => unmet.iter().any(is),
            Gate::Open { .. } | Gate::Done { .. } => false,
        };
        match self {
            Self::CardRemoved => unmet(|u| *u == Unmet::CardAway),
            Self::CardReadOnly => unmet(|u| *u == Unmet::CardReadOnly),
            Self::CopyAway(_) => unmet(|u| matches!(u, Unmet::CopiesMissing(_))),
            _ => !matches!(gate, Gate::Done { .. }),
        }
    }

    /// The condition it says itself.
    fn says(&self, unmet: Unmet) -> bool {
        match self {
            Self::CardRemoved => unmet == Unmet::CardAway,
            Self::CardReadOnly => unmet == Unmet::CardReadOnly,
            Self::CopyAway(_) => matches!(unmet, Unmet::CopiesMissing(_)),
            _ => false,
        }
    }
}

/// What the card of the gate shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct GateFacts {
    pub(crate) look: Look,
    /// The name of the card.
    pub(crate) card: String,
    /// Where the copies are, as it is shown.
    pub(crate) destination: String,
    /// So many of so many files were looked at by the deletion under way.
    pub(crate) running: Option<(usize, usize)>,
    pub(crate) stopped: Option<Stopped>,
    /// What deleting waits for while something else is under way.
    pub(crate) waits_for: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mark {
    Good,
    /// On its way: the upload (D83 has it apart from what went wrong).
    Waiting,
    Warning,
    Note,
}

/// A row of the list, with a subtitle only where it says more.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Row {
    mark: Mark,
    title: String,
    subtitle: String,
    /// The error of the system, for the tooltip and a screen reader.
    detail: Option<String>,
}

/// The button that deletes.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Delete {
    label: String,
    /// Why it is off.
    off: Option<String>,
}

mod imp {
    use super::*;

    #[derive(Default, gtk::CompositeTemplate)]
    #[template(resource = "/me/bojanowski/Harvest/ui/gate-card.ui")]
    pub(crate) struct GateCard {
        #[template_child]
        pub(crate) list: TemplateChild<gtk::ListBox>,
        /// What the list shows.
        pub(super) rows: RefCell<Vec<Row>>,
        pub(crate) smooth: SmoothBar,
        #[template_child]
        pub(crate) progress_list: TemplateChild<gtk::ListBox>,
        #[template_child]
        pub(crate) progress_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub(crate) progress_bar: TemplateChild<gtk::ProgressBar>,
        #[template_child]
        pub(crate) delete_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub(crate) delete_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub(crate) cancel_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub(crate) caption: TemplateChild<gtk::Label>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for GateCard {
        const NAME: &'static str = "HarvestGateCard";
        type Type = super::GateCard;
        type ParentType = adw::Bin;

        fn class_init(klass: &mut Self::Class) {
            klass.bind_template();
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for GateCard {}
    impl WidgetImpl for GateCard {}
    impl BinImpl for GateCard {}
}

glib::wrapper! {
    pub(crate) struct GateCard(ObjectSubclass<imp::GateCard>)
        @extends adw::Bin, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl GateCard {
    pub(crate) fn show(&self, facts: &GateFacts) {
        let imp = self.imp();
        // The target first: without one the action cannot be done. The action
        // stays, or the button would lose the keyboard focus.
        imp.delete_button
            .set_action_target_value(Some(&facts.look.import.to_variant()));
        imp.delete_button
            .set_action_name(Some("win.delete-from-card"));

        let running = facts.running;
        // A deletion that starts shows where it is at once.
        let went_on = imp.progress_list.is_visible();
        imp.progress_list.set_visible(running.is_some());
        imp.list.set_visible(running.is_none());
        self.show_rows(if running.is_none() {
            rows(facts)
        } else {
            Vec::new()
        });
        if let Some((done, of)) = running {
            imp.progress_label.set_label(&progress_text(done, of));
            let fraction = if of == 0 {
                0.0
            } else {
                done as f64 / of as f64
            };
            if went_on {
                imp.smooth.set(&imp.progress_bar, fraction);
            } else {
                imp.smooth.set_now(&imp.progress_bar, fraction);
            }
        }

        let delete = if running.is_some() {
            None
        } else {
            delete(facts)
        };
        imp.delete_button.set_visible(delete.is_some());
        if let Some(delete) = &delete {
            imp.delete_label.set_label(&delete.label);
            imp.delete_button.set_sensitive(delete.off.is_none());
            imp.delete_button.set_tooltip_text(delete.off.as_deref());
        }
        imp.cancel_button.set_visible(running.is_some());
        let caption = caption(facts);
        imp.caption.set_visible(caption.is_some());
        imp.caption.set_label(&caption.unwrap_or_default());
        self.set_visible(true);
    }

    /// Shows `rows` in the place of those before. The keyboard focus stays
    /// at its place among them; with fewer of them GTK gives it to the first.
    fn show_rows(&self, rows: Vec<Row>) {
        let imp = self.imp();
        if *imp.rows.borrow() == rows {
            return;
        }
        let focused = (self.root().and_then(|root| root.focus()))
            .and_downcast::<gtk::ListBoxRow>()
            .filter(|row| row.is_ancestor(&*imp.list))
            .map(|row| row.index());
        imp.list.remove_all();
        for row in &rows {
            imp.list.append(&row_widget(row));
        }
        if let Some(row) = focused.and_then(|index| imp.list.row_at_index(index)) {
            row.grab_focus();
        }
        imp.rows.replace(rows);
    }

    /// Gives the keyboard focus to “Cancel” of a deletion under way.
    pub(crate) fn focus_cancel(&self) {
        self.imp().cancel_button.grab_focus();
    }

    /// Its buttons (debug builds, for the tour).
    #[cfg(debug_assertions)]
    pub(crate) fn buttons(&self) -> (gtk::Button, gtk::Button) {
        let imp = self.imp();
        (imp.delete_button.clone(), imp.cancel_button.clone())
    }

    /// What the button that deletes says (debug builds, for the tour).
    #[cfg(debug_assertions)]
    pub(crate) fn delete_text(&self) -> String {
        self.imp().delete_label.text().to_string()
    }

    /// The titles and subtitles of its rows, and the line under the button
    /// (debug builds, for the tour).
    #[cfg(debug_assertions)]
    pub(crate) fn texts(&self) -> Vec<String> {
        let imp = self.imp();
        let mut found = Vec::new();
        let mut child = imp.list.first_child();
        while let Some(row) = child {
            child = row.next_sibling();
            if let Some(row) = row.downcast_ref::<adw::ActionRow>() {
                found.push(row.title().to_string());
                found.extend(row.subtitle().map(|s| s.to_string()));
            }
        }
        found.retain(|text| !text.is_empty());
        if imp.progress_list.is_visible() {
            found.push(imp.progress_label.label().to_string());
        }
        if imp.caption.is_visible() {
            found.push(imp.caption.label().to_string());
        }
        found
    }
}

fn row_widget(row: &Row) -> adw::ActionRow {
    let (icon, class) = match row.mark {
        Mark::Good => ("object-select-symbolic", "success"),
        Mark::Waiting => ("content-loading-symbolic", "dimmed"),
        Mark::Warning => ("dialog-warning-symbolic", "warning"),
        Mark::Note => ("action-unavailable-symbolic", "dimmed"),
    };
    super::marked_row(
        &row.title,
        &row.subtitle,
        row.detail.as_deref(),
        icon,
        class,
    )
}

/// “Deleting from the card: 60 of 140”.
fn progress_text(done: usize, of: usize) -> String {
    // Translators: {done} and {total} are numbers of files.
    gettext("Deleting from the card: {done} of {total}")
        .replace("{done}", &done.to_string())
        .replace("{total}", &of.to_string())
}

/// “60 of 140 files were deleted”.
fn deleted_text(look: &Look) -> String {
    // Translators: of the files of an import, from its card; the form
    // follows {total}.
    ngettext(
        "{done} of {total} file was deleted",
        "{done} of {total} files were deleted",
        count(look.files),
    )
    .replace("{done}", &look.deleted.to_string())
    .replace("{total}", &look.files.to_string())
}

/// “1 file changed and will stay on the card”.
pub(super) fn stay_text(stay: usize) -> String {
    // Translators: files on the card that are not as they were imported.
    ngettext(
        "{n} file changed and will stay on the card",
        "{n} files changed and will stay on the card",
        count(stay),
    )
    .replace("{n}", &stay.to_string())
}

/// “140 files deleted from card LUMIX”.
pub(super) fn done_text(deleted: usize, card: &str) -> String {
    ngettext(
        "{n} file deleted from card {card}",
        "{n} files deleted from card {card}",
        count(deleted),
    )
    .replace("{n}", &deleted.to_string())
    .replace("{card}", card)
}

/// Why a condition is not met.
fn unmet_text(unmet: Unmet, card: &str) -> String {
    let with = |text: String, n: usize| text.replace("{n}", &n.to_string());
    match unmet {
        Unmet::NotFinished(0) => gettext("The import is not finished"),
        Unmet::NotFinished(n) => with(
            ngettext(
                "{n} file waits to be copied",
                "{n} files wait to be copied",
                count(n),
            ),
            n,
        ),
        Unmet::Failed(n) => with(
            ngettext(
                "{n} file was not copied",
                "{n} files were not copied",
                count(n),
            ),
            n,
        ),
        Unmet::Warned(n) => with(
            ngettext(
                "{n} file has a warning",
                "{n} files have a warning",
                count(n),
            ),
            n,
        ),
        Unmet::Unconfirmed(n) => with(
            ngettext(
                "{n} file has no verified copy",
                "{n} files have no verified copy",
                count(n),
            ),
            n,
        ),
        Unmet::CardChanged => gettext("The contents of the card changed during the import"),
        Unmet::CardAway => gettext("Insert card {source}").replace("{source}", card),
        Unmet::CardReadOnly => gettext("The card is read-only"),
        Unmet::CopiesMissing(n) => with(
            ngettext(
                "The copy of {n} file is gone or changed",
                "The copies of {n} files are gone or changed",
                count(n),
            ),
            n,
        ),
        Unmet::NotUploaded(n) => with(
            ngettext(
                "{n} file waits for its upload to Immich",
                "{n} files wait for their upload to Immich",
                count(n),
            ),
            n,
        ),
        Unmet::UploadFailed(n) => with(
            ngettext(
                "{n} file was not uploaded to Immich",
                "{n} files were not uploaded to Immich",
                count(n),
            ),
            n,
        ),
    }
}

/// The title and text of the notification of a deletion that ended: `gone`
/// files were deleted from `card`; why it `stopped`, or the copy that
/// `changed`.
pub(super) fn notification(
    gone: usize,
    card: &str,
    stopped: Option<&Stopped>,
    changed: Option<&str>,
) -> (String, Option<String>) {
    let done = (gone > 0).then(|| done_text(gone, card));
    let why = match (changed, stopped) {
        (Some(name), _) => changed_text(name),
        (None, Some(stopped)) => stopped_texts(stopped, card).0,
        (None, None) => return (done.unwrap_or_default(), None),
    };
    (why, done)
}

fn changed_text(name: &str) -> String {
    gettext("The copy {name} changed since the import").replace("{name}", name)
}

/// Why a deletion stopped, how far it got, and the error behind it.
fn stopped_row(stopped: &Stopped, facts: &GateFacts) -> Row {
    let (title, rest, detail) = stopped_texts(stopped, &facts.card);
    Row {
        mark: Mark::Warning,
        title,
        subtitle: sentences(&deleted_text(&facts.look), rest),
        detail,
    }
}

/// Why a deletion stopped, what can be done, and the error behind it.
fn stopped_texts(stopped: &Stopped, card: &str) -> (String, Option<String>, Option<String>) {
    match stopped {
        // Translators: the deletion of the files from the card.
        Stopped::Cancelled => (gettext("Deletion stopped"), None, None),
        Stopped::CardRemoved => (
            gettext("Card {source} was removed").replace("{source}", card),
            Some(gettext(
                "The rest can be deleted once the card is in the reader.",
            )),
            None,
        ),
        Stopped::CopyAway(name) => (
            // Translators: {name} is the name of a file.
            gettext("The copy {name} is not in its place").replace("{name}", name),
            Some(gettext("The rest can be deleted once it is back.")),
            None,
        ),
        Stopped::CopyUnreadable(name, e) => (
            gettext("The copy {name} cannot be read").replace("{name}", name),
            None,
            Some(system_said(e)),
        ),
        Stopped::CardReadOnly => (gettext("The card is read-only"), None, None),
        Stopped::Card(e) => (
            gettext("A file cannot be deleted from the card"),
            None,
            Some(system_said(e)),
        ),
        Stopped::Database(e) => (
            gettext("Could not record what was deleted"),
            None,
            Some(e.clone()),
        ),
        Stopped::Server(e) => {
            let (title, rest) = error_texts(e);
            let rest = (!rest.is_empty()).then_some(rest);
            (title, rest, Some(detail(e)))
        }
        Stopped::NoKey => (
            gettext("There is no API key for the Immich server"),
            None,
            None,
        ),
        Stopped::Keyring(e) => {
            let (title, said) = keyring_texts(e);
            (title, None, said)
        }
    }
}

/// `first` as a sentence, and `rest` after it.
fn sentences(first: &str, rest: Option<String>) -> String {
    match rest {
        Some(rest) => format!("{first}. {rest}"),
        None => format!("{first}."),
    }
}

/// The rows of the card while nothing is deleted.
fn rows(facts: &GateFacts) -> Vec<Row> {
    let look = &facts.look;
    let row = |mark, title, subtitle| Row {
        mark,
        title,
        subtitle,
        detail: None,
    };
    if let Some(name) = &look.changed {
        let title = changed_text(name);
        let rest = gettext("Nothing more will be deleted from the card.");
        let subtitle = sentences(&deleted_text(look), Some(rest));
        return vec![row(Mark::Warning, title, subtitle)];
    }
    let stopped = facts.stopped.as_ref().filter(|s| s.holds(&look.gate));
    let mut rows: Vec<Row> = stopped.map(|s| stopped_row(s, facts)).into_iter().collect();
    let stay = match &look.gate {
        Gate::Closed(unmet) => {
            for unmet in unmet {
                if !stopped.is_some_and(|s| s.says(*unmet)) {
                    let reason = unmet_text(*unmet, &facts.card);
                    let mark = match unmet {
                        Unmet::NotUploaded(_) => Mark::Waiting,
                        _ => Mark::Warning,
                    };
                    rows.push(row(mark, reason, String::new()));
                }
            }
            0
        }
        Gate::Open { files, stay, .. } => {
            let copies = ngettext(
                // Translators: {path} is the destination folder.
                "{n} copy in {path}",
                "{n} copies in {path}",
                count(*files),
            )
            .replace("{n}", &files.to_string())
            .replace("{path}", &facts.destination);
            rows.push(row(Mark::Good, gettext("Copies verified"), copies));
            *stay
        }
        Gate::Done { deleted, stay } => {
            if *deleted > 0 {
                let title = done_text(*deleted, &facts.card);
                rows.push(row(Mark::Good, title, String::new()));
            }
            *stay
        }
    };
    let open = !matches!(look.gate, Gate::Done { .. });
    if look.deleted > 0 && open && stopped.is_none() {
        rows.push(row(Mark::Note, deleted_text(look), String::new()));
    }
    if stay > 0 {
        rows.push(row(Mark::Note, stay_text(stay), String::new()));
    }
    rows
}

/// The button, unless there is nothing to delete or never will be.
fn delete(facts: &GateFacts) -> Option<Delete> {
    let look = &facts.look;
    let (files, off) = match &look.gate {
        _ if look.changed.is_some() => return None,
        Gate::Done { .. } => return None,
        Gate::Closed(unmet) => (
            look.files - look.deleted,
            unmet.first().map(|u| unmet_text(*u, &facts.card)),
        ),
        Gate::Open { files, .. } => (*files, None),
    };
    Some(Delete {
        label: delete_label(files, look.deleted > 0),
        off: off.or_else(|| facts.waits_for.clone()),
    })
}

/// “Delete 140 Files From the Card”, “Delete the Remaining 80 Files…”.
fn delete_label(files: usize, remaining: bool) -> String {
    let label = if remaining {
        ngettext(
            "_Delete the Remaining {n} File From the Card",
            "_Delete the Remaining {n} Files From the Card",
            count(files),
        )
    } else {
        ngettext(
            "_Delete {n} File From the Card",
            "_Delete {n} Files From the Card",
            count(files),
        )
    };
    label.replace("{n}", &files.to_string())
}

/// The line under the button.
fn caption(facts: &GateFacts) -> Option<String> {
    let look = &facts.look;
    if facts.running.is_some() {
        return Some(gettext("The current file will be finished first."));
    }
    let format = || gettext("It is best to format the card in the camera.");
    match &look.gate {
        _ if look.changed.is_some() => None,
        // That does not change any more, or only when they are tried again.
        Gate::Closed(unmet)
            if unmet.iter().any(|unmet| {
                matches!(
                    unmet,
                    Unmet::CardChanged | Unmet::Failed(_) | Unmet::Warned(_)
                )
            }) =>
        {
            None
        }
        Gate::Closed(_) => Some(gettext(
            "The button will be active once all the conditions are met.",
        )),
        Gate::Open { .. } => Some(sentences(
            &gettext("Only the files of this import will be deleted"),
            Some(format()),
        )),
        Gate::Done { deleted, .. } => (*deleted > 0).then(format),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn look(gate: Gate) -> Look {
        Look {
            import: 1,
            gate,
            files: 140,
            deleted: 0,
            changed: None,
            raw_left: 0,
            not_uploaded: 0,
            deleted_at: None,
        }
    }

    fn facts(gate: Gate) -> GateFacts {
        GateFacts {
            look: look(gate),
            card: "LUMIX".to_owned(),
            destination: "~/Pictures".to_owned(),
            running: None,
            stopped: None,
            waits_for: None,
        }
    }

    fn open(files: usize, deleted: usize, stay: usize) -> Gate {
        Gate::Open {
            files,
            bytes: files as u64,
            deleted,
            stay,
        }
    }

    fn texts(facts: &GateFacts) -> Vec<(Mark, String)> {
        (rows(facts).into_iter())
            .map(|r| match r.subtitle.is_empty() {
                true => (r.mark, r.title),
                false => (r.mark, format!("{}: {}", r.title, r.subtitle)),
            })
            .collect()
    }

    #[test]
    fn an_open_gate_says_where_the_copies_are_in_one_row() {
        let facts = facts(open(140, 0, 0));
        let row = "Copies verified: 140 copies in ~/Pictures".to_owned();
        assert_eq!(texts(&facts), [(Mark::Good, row)]);
        let button = delete(&facts).unwrap();
        assert_eq!(button.label, "_Delete 140 Files From the Card");
        assert_eq!(button.off, None);
        assert_eq!(
            caption(&facts).unwrap(),
            "Only the files of this import will be deleted. \
             It is best to format the card in the camera."
        );
    }

    /// Only why it is closed is told, a reason a row, and the first one by
    /// the button.
    #[test]
    fn a_closed_gate_says_only_what_is_not_met() {
        let unmet = vec![
            Unmet::Failed(2),
            Unmet::CardAway,
            Unmet::NotUploaded(12),
            Unmet::UploadFailed(1),
        ];
        let facts = facts(Gate::Closed(unmet));
        // The upload is on its way, no warning (D83); one that failed does
        // not go by itself.
        let rows = [
            (Mark::Warning, "2 files were not copied"),
            (Mark::Warning, "Insert card LUMIX"),
            (Mark::Waiting, "12 files wait for their upload to Immich"),
            (Mark::Warning, "1 file was not uploaded to Immich"),
        ]
        .map(|(mark, text)| (mark, text.to_owned()));
        assert_eq!(texts(&facts), rows);
        let button = delete(&facts).unwrap();
        assert_eq!(button.off.as_deref(), Some("2 files were not copied"));
        // Files that were not copied do not get their copies by waiting.
        assert_eq!(caption(&facts), None);
    }

    #[test]
    fn a_gate_that_can_still_open_says_when() {
        let facts = facts(Gate::Closed(vec![Unmet::CardAway, Unmet::NotUploaded(12)]));
        assert!(caption(&facts).unwrap().contains("once all the conditions"));
    }

    #[test]
    fn each_condition_has_a_reason_of_its_own() {
        let all = [
            Unmet::NotFinished(0),
            Unmet::NotFinished(3),
            Unmet::Failed(3),
            Unmet::Warned(3),
            Unmet::Unconfirmed(3),
            Unmet::CardChanged,
            Unmet::CardAway,
            Unmet::CardReadOnly,
            Unmet::CopiesMissing(3),
            Unmet::NotUploaded(3),
            Unmet::UploadFailed(3),
        ];
        let mut reasons: Vec<String> = all.map(|u| unmet_text(u, "LUMIX")).to_vec();
        assert!(reasons.iter().all(|r| !r.contains('{')), "{reasons:?}");
        reasons.sort();
        reasons.dedup();
        assert_eq!(reasons.len(), all.len());
    }

    /// Condition 7 is not met by a copy that is away and by one that is
    /// there with another size or time: the reason tells both.
    #[test]
    fn a_copy_not_in_its_place_is_told_as_gone_or_changed() {
        let facts = facts(Gate::Closed(vec![Unmet::CopiesMissing(1)]));
        let reason = "The copy of 1 file is gone or changed".to_owned();
        assert_eq!(texts(&facts), [(Mark::Warning, reason.clone())]);
        assert_eq!(delete(&facts).unwrap().off, Some(reason));
        assert_eq!(
            unmet_text(Unmet::CopiesMissing(3), "LUMIX"),
            "The copies of 3 files are gone or changed"
        );
    }

    /// With something else under way the button waits for it.
    #[test]
    fn nothing_is_deleted_while_something_else_is_under_way() {
        let mut facts = facts(open(140, 0, 0));
        facts.waits_for = Some("Files are being renamed".to_owned());
        assert_eq!(delete(&facts).unwrap().off, facts.waits_for);
    }

    #[test]
    fn the_files_deleted_so_far_and_those_that_stay_are_told() {
        let mut facts = facts(open(79, 60, 1));
        facts.look.deleted = 60;
        let rows = [
            (Mark::Good, "Copies verified: 79 copies in ~/Pictures"),
            (Mark::Note, "60 of 140 files were deleted"),
            (Mark::Note, "1 file changed and will stay on the card"),
        ]
        .map(|(mark, text)| (mark, text.to_owned()));
        assert_eq!(texts(&facts), rows);
        assert_eq!(
            delete(&facts).unwrap().label,
            "_Delete the Remaining 79 Files From the Card"
        );
        facts.look.deleted = 138;
        facts.look.gate = Gate::Done {
            deleted: 138,
            stay: 2,
        };
        let rows = [
            (Mark::Good, "138 files deleted from card LUMIX"),
            (Mark::Note, "2 files changed and will stay on the card"),
        ]
        .map(|(mark, text)| (mark, text.to_owned()));
        assert_eq!(texts(&facts), rows);
        assert_eq!(delete(&facts), None);
        // Nothing was deleted: there is only what stays.
        facts.look.deleted = 0;
        facts.look.gate = Gate::Done {
            deleted: 0,
            stay: 3,
        };
        let stays = "3 files changed and will stay on the card".to_owned();
        assert_eq!(texts(&facts), [(Mark::Note, stays)]);
        assert_eq!(caption(&facts), None);
    }

    /// A copy that changed closes the gate for good: nothing is offered.
    #[test]
    fn a_changed_copy_is_the_only_thing_told() {
        let mut facts = facts(Gate::Closed(vec![Unmet::Unconfirmed(1), Unmet::CardAway]));
        facts.look.changed = Some("P1021394.JPG".to_owned());
        facts.look.deleted = 60;
        let row = "The copy P1021394.JPG changed since the import: \
                   60 of 140 files were deleted. Nothing more will be deleted from the card.";
        assert_eq!(texts(&facts), [(Mark::Warning, row.to_owned())]);
        assert_eq!((delete(&facts), caption(&facts)), (None, None));
        // Nor is it with a card that changed, though the reason is told.
        facts.look.changed = None;
        facts.look.gate = Gate::Closed(vec![Unmet::CardChanged]);
        assert_eq!(caption(&facts), None);
        assert!(delete(&facts).unwrap().off.is_some());
    }

    /// Why a deletion stopped is told instead of the condition that says
    /// the same, until that is met again.
    #[test]
    fn why_a_deletion_stopped_is_told_while_it_holds() {
        let mut facts = facts(Gate::Closed(vec![Unmet::CardAway]));
        facts.look.deleted = 60;
        facts.stopped = Some(Stopped::CardRemoved);
        let row = "Card LUMIX was removed: 60 of 140 files were deleted. \
                   The rest can be deleted once the card is in the reader.";
        assert_eq!(texts(&facts), [(Mark::Warning, row.to_owned())]);
        facts.look.gate = open(80, 60, 0);
        assert_eq!(texts(&facts)[0].0, Mark::Good, "the card is back");
        // A copy that is away, next to another condition.
        facts.stopped = Some(Stopped::CopyAway("P1.JPG".to_owned()));
        facts.look.gate = Gate::Closed(vec![Unmet::CopiesMissing(80), Unmet::NotUploaded(3)]);
        let told = texts(&facts);
        assert!(told[0].1.starts_with("The copy P1.JPG is not in its place"));
        assert_eq!(told.len(), 2, "{told:?}");
        facts.look.gate = open(80, 60, 0);
        assert_eq!(texts(&facts)[0].0, Mark::Good, "the copy is back");
        // One that was cancelled says so over what can be deleted.
        facts.stopped = Some(Stopped::Cancelled);
        let told = texts(&facts);
        assert_eq!(told[0].1, "Deletion stopped: 60 of 140 files were deleted.");
        assert_eq!(told.len(), 2, "{told:?}");
        // The server was not asked: they can be deleted once it answers.
        let server = [
            (
                Stopped::Server(ImmichError::Unreachable("timeout".to_owned())),
                "The Immich server does not answer: 60 of 140 files were deleted.",
            ),
            (
                Stopped::NoKey,
                "There is no API key for the Immich server: 60 of 140 files were deleted.",
            ),
            (
                Stopped::Keyring(KeyringError::NotUnlocked),
                "The keyring was not unlocked: 60 of 140 files were deleted.",
            ),
        ];
        for (stopped, row) in server {
            facts.stopped = Some(stopped);
            let told = texts(&facts);
            assert_eq!(told[0], (Mark::Warning, row.to_owned()));
            assert_eq!(told.len(), 2, "{told:?}");
        }
        facts.look.gate = Gate::Done {
            deleted: 140,
            stay: 0,
        };
        assert_eq!(texts(&facts).len(), 1);
    }

    #[test]
    fn a_notification_tells_how_a_deletion_ended() {
        let done = "140 files deleted from card LUMIX".to_owned();
        assert_eq!(notification(140, "LUMIX", None, None), (done.clone(), None));
        let removed = "Card LUMIX was removed".to_owned();
        assert_eq!(
            notification(140, "LUMIX", Some(&Stopped::CardRemoved), None),
            (removed.clone(), Some(done.clone()))
        );
        assert_eq!(
            notification(0, "LUMIX", Some(&Stopped::CardRemoved), None),
            (removed, None)
        );
        let changed = "The copy P1.JPG changed since the import".to_owned();
        assert_eq!(
            notification(140, "LUMIX", None, Some("P1.JPG")),
            (changed, Some(done))
        );
    }

    #[test]
    fn a_deletion_under_way_says_how_far_it_got() {
        let mut facts = facts(open(140, 0, 0));
        facts.running = Some((60, 140));
        assert_eq!(progress_text(60, 140), "Deleting from the card: 60 of 140");
        assert_eq!(
            caption(&facts).unwrap(),
            "The current file will be finished first."
        );
    }

    #[test]
    fn what_stopped_a_deletion_has_a_text_with_its_error_aside() {
        let error = |code| Why::Card(io::Error::from_raw_os_error(code));
        assert_eq!(
            Stopped::of(&error(libc::EROFS)),
            Some(Stopped::CardReadOnly)
        );
        assert!(matches!(
            Stopped::of(&error(libc::EIO)),
            Some(Stopped::Card(_))
        ));
        assert_eq!(Stopped::of(&Why::CopyChanged("/a/P1.JPG".into())), None);
        let away = Stopped::of(&Why::CopyAway("/a/P1.JPG".into()));
        assert_eq!(away, Some(Stopped::CopyAway("P1.JPG".to_owned())));
        let mut facts = facts(open(140, 0, 0));
        facts.stopped = Stopped::of(&error(libc::EIO));
        let row = &rows(&facts)[0];
        assert_eq!(row.title, "A file cannot be deleted from the card");
        // What the system said, without the number of its error.
        let said = io::Error::from_raw_os_error(libc::EIO).to_string();
        let words = said.split(" (os error").next().unwrap_or_default();
        let detail = row.detail.as_deref().unwrap_or_default();
        assert!(
            detail.contains(words) && !detail.contains("os error"),
            "{detail}"
        );
    }
}
