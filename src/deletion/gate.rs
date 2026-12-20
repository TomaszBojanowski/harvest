// SPDX-License-Identifier: GPL-3.0-or-later

//! The gate of the deletion from a card (D56): eight conditions, for the
//! whole import. One file that does not meet one closes it for all.

use crate::db::FileState;

/// The issue of a file whose copy was not the one of the import when it was
/// read once more before its deletion (D57): it closes the gate for good.
pub(crate) const COPY_CHANGED: &str = "copy_changed";

/// What the gate needs of a file of the import.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FileFacts {
    pub(crate) state: FileState,
    pub(crate) size: u64,
    /// The sum of the card read in this import, which its copy had too.
    pub(crate) sha1: Option<String>,
    /// Its error or warning.
    pub(crate) issue: Option<String>,
    /// The file on the card was gone or changed (D40).
    pub(crate) source_changed: bool,
    /// The copy is a plain file of the size and time of its verification,
    /// not on the card itself, nor in the memory of a sandbox.
    pub(crate) copy_in_place: bool,
    /// What is in its place on the card is not the file of the plan.
    pub(crate) stays: bool,
    /// The server of the settings has it, not in its trash (D54).
    pub(crate) uploaded: bool,
    /// Its upload failed, or the server has it in its trash: it is not
    /// uploaded by itself (D87).
    pub(crate) upload_failed: bool,
}

impl FileFacts {
    /// Its copy was verified, and it was not deleted from the card yet.
    fn is_left(&self) -> bool {
        self.state.has_copy() && self.state != FileState::DeletedFromCard
    }
}

/// The card of the import.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Card {
    /// Not the one of this UUID and label (D51).
    Away,
    ReadOnly,
    Writable,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Facts {
    /// The import came to its end.
    pub(crate) finished: bool,
    pub(crate) files: Vec<FileFacts>,
    pub(crate) card: Card,
    /// “Delete only after the upload”.
    pub(crate) after_upload: bool,
}

/// A condition that is not met, and what it waits for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Unmet {
    /// So many files are not copied yet.
    NotFinished(usize),
    /// So many files were not copied.
    Failed(usize),
    /// So many files have a warning.
    Warned(usize),
    /// So many files have no confirmed copy.
    Unconfirmed(usize),
    /// What is on the card is not what was planned.
    CardChanged,
    CardAway,
    CardReadOnly,
    /// So many copies are not in their place.
    CopiesMissing(usize),
    /// So many files wait for their upload.
    NotUploaded(usize),
    /// So many files were not uploaded, and are not by themselves.
    UploadFailed(usize),
}

/// What can be done with the files of an import that are on its card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Gate {
    /// Why not, in the order of the conditions.
    Closed(Vec<Unmet>),
    /// So many files of so many bytes can be deleted; some may have been,
    /// and some stay, as they changed on the card.
    Open {
        files: usize,
        bytes: u64,
        deleted: usize,
        stay: usize,
    },
    /// None is left to delete.
    Done { deleted: usize, stay: usize },
}

type Condition = fn(&Facts) -> Option<Unmet>;

/// The conditions of D56, in its order.
const CONDITIONS: [Condition; 9] = [
    finished,
    without_errors,
    without_warnings,
    confirmed,
    card_as_planned,
    card_there,
    copies_in_place,
    uploaded,
    not_uploaded,
];

/// The gate of an import with these facts.
pub(crate) fn gate(facts: &Facts) -> Gate {
    let count = |is: fn(&FileFacts) -> bool| facts.files.iter().filter(|f| is(f)).count();
    let deleted = count(|f| f.state == FileState::DeletedFromCard);
    let stay = count(|f| f.is_left() && f.stays);
    let done = Gate::Done { deleted, stay };
    // There is nothing left to ask for, with the card away too.
    if deleted > 0 && deleted + stay == facts.files.len() {
        return done;
    }
    let unmet: Vec<Unmet> = CONDITIONS.iter().filter_map(|c| c(facts)).collect();
    if !unmet.is_empty() {
        return Gate::Closed(unmet);
    }
    let left: Vec<&FileFacts> = (facts.files.iter())
        .filter(|f| f.is_left() && !f.stays)
        .collect();
    if left.is_empty() {
        return done;
    }
    Gate::Open {
        files: left.len(),
        bytes: left.iter().map(|f| f.size).sum(),
        deleted,
        stay,
    }
}

/// `Some` of the number of files that are so, unless there is none.
fn some(
    facts: &Facts,
    is: impl Fn(&FileFacts) -> bool,
    unmet: fn(usize) -> Unmet,
) -> Option<Unmet> {
    let files = facts.files.iter().filter(|file| is(file)).count();
    (files > 0).then(|| unmet(files))
}

/// 1. The import came to its end, with no file left to copy.
fn finished(facts: &Facts) -> Option<Unmet> {
    let waits = |f: &FileFacts| matches!(f.state, FileState::Pending | FileState::Copied);
    let waiting = some(facts, waits, Unmet::NotFinished);
    waiting.or((!facts.finished).then_some(Unmet::NotFinished(0)))
}

/// 2. No file was left out: failed, empty or abandoned.
fn without_errors(facts: &Facts) -> Option<Unmet> {
    some(facts, |f| f.state == FileState::Error, Unmet::Failed)
}

/// 3. No file has a warning.
fn without_warnings(facts: &Facts) -> Option<Unmet> {
    let warned =
        |f: &FileFacts| f.state.has_copy() && f.issue.as_deref().is_some_and(|i| i != COPY_CHANGED);
    some(facts, warned, Unmet::Warned)
}

/// 4. Each file has a sum read from the card in this import, which its copy
///    had on the disk (D37), and still had when it was last read (D57).
fn confirmed(facts: &Facts) -> Option<Unmet> {
    let is_sum = |sum: &str| sum.len() == 40 && sum.bytes().all(|b| b.is_ascii_hexdigit());
    let unconfirmed = |f: &FileFacts| {
        f.state.has_copy()
            && (!f.sha1.as_deref().is_some_and(is_sum) || f.issue.as_deref() == Some(COPY_CHANGED))
    };
    some(facts, unconfirmed, Unmet::Unconfirmed)
}

/// 5. The card was as planned (D40).
fn card_as_planned(facts: &Facts) -> Option<Unmet> {
    let changed = facts.files.iter().any(|f| f.source_changed);
    changed.then_some(Unmet::CardChanged)
}

/// 6. The card of this import is there, and can be written to.
fn card_there(facts: &Facts) -> Option<Unmet> {
    match facts.card {
        Card::Away => Some(Unmet::CardAway),
        Card::ReadOnly => Some(Unmet::CardReadOnly),
        Card::Writable => None,
    }
}

/// 7. Each copy of a file still on the card is in its place.
fn copies_in_place(facts: &Facts) -> Option<Unmet> {
    let missing = |f: &FileFacts| f.is_left() && !f.copy_in_place;
    some(facts, missing, Unmet::CopiesMissing)
}

/// 8. When that was asked for, each of them is on the server: none waits
///    for its upload,
fn uploaded(facts: &Facts) -> Option<Unmet> {
    if !facts.after_upload {
        return None;
    }
    let waits = |f: &FileFacts| f.is_left() && !f.uploaded && !f.upload_failed;
    some(facts, waits, Unmet::NotUploaded)
}

/// and none failed or is in the trash of the server, which are not
/// uploaded by themselves (D87).
fn not_uploaded(facts: &Facts) -> Option<Unmet> {
    if !facts.after_upload {
        return None;
    }
    let failed = |f: &FileFacts| f.is_left() && !f.uploaded && f.upload_failed;
    some(facts, failed, Unmet::UploadFailed)
}

/// Each condition has tests of its own, in which all the others are met: a
/// condition left out fails its own tests and no other.
#[cfg(test)]
mod tests {
    use super::*;

    const SUM: &str = "da39a3ee5e6b4b0d3255bfef95601890afd80709";

    fn file() -> FileFacts {
        FileFacts {
            state: FileState::Verified,
            size: 100,
            sha1: Some(SUM.to_owned()),
            issue: None,
            source_changed: false,
            copy_in_place: true,
            stays: false,
            uploaded: false,
            upload_failed: false,
        }
    }

    /// An import of 140 files that meets every condition.
    fn facts() -> Facts {
        Facts {
            finished: true,
            files: vec![file(); 140],
            card: Card::Writable,
            after_upload: false,
        }
    }

    /// The gate with the files `change` changes: these, and no other.
    fn with(files: &[usize], change: impl Fn(&mut FileFacts)) -> Gate {
        let mut facts = facts();
        for file in files {
            change(&mut facts.files[*file]);
        }
        gate(&facts)
    }

    fn closed(gate: &Gate, by: Unmet) {
        assert_eq!(*gate, Gate::Closed(vec![by]));
    }

    fn is_open(gate: &Gate) -> bool {
        matches!(gate, Gate::Open { .. })
    }

    #[test]
    fn the_gate_is_open_when_every_condition_is_met() {
        let open = Gate::Open {
            files: 140,
            bytes: 14_000,
            deleted: 0,
            stay: 0,
        };
        assert_eq!(gate(&facts()), open);
        // With a file uploaded and one found on the disk already too.
        assert!(is_open(&with(&[3], |f| f.state = FileState::Uploaded)));
    }

    /// What was deleted is not deleted again, and needs no copy any more.
    #[test]
    fn the_files_deleted_are_counted_and_the_rest_can_be() {
        let mut facts = facts();
        for file in &mut facts.files[..60] {
            file.state = FileState::DeletedFromCard;
            file.copy_in_place = false;
        }
        let open = Gate::Open {
            files: 80,
            bytes: 8_000,
            deleted: 60,
            stay: 0,
        };
        assert_eq!(gate(&facts), open);
        facts.after_upload = true;
        for file in &mut facts.files[60..] {
            file.uploaded = true;
        }
        assert_eq!(gate(&facts), open);
        for file in &mut facts.files {
            file.state = FileState::DeletedFromCard;
        }
        let done = Gate::Done {
            deleted: 140,
            stay: 0,
        };
        assert_eq!(gate(&facts), done);
        // It asks for nothing then, nor for the card.
        facts.card = Card::Away;
        assert_eq!(gate(&facts), done);
    }

    /// A file that changed on the card is not one to delete; its copy is
    /// asked for like any other.
    #[test]
    fn a_file_that_stays_is_not_counted() {
        let stays = |f: &mut FileFacts| f.stays = true;
        let open = Gate::Open {
            files: 138,
            bytes: 13_800,
            deleted: 0,
            stay: 2,
        };
        assert_eq!(with(&[0, 139], stays), open);
        let all: Vec<usize> = (0..140).collect();
        let none = Gate::Done {
            deleted: 0,
            stay: 140,
        };
        assert_eq!(with(&all, stays), none);
        // Nothing was deleted: the conditions are told all the same.
        let mut facts = facts();
        facts.files.iter_mut().for_each(stays);
        facts.card = Card::Away;
        closed(&gate(&facts), Unmet::CardAway);
        let away = |f: &mut FileFacts| {
            f.stays = true;
            f.copy_in_place = false;
        };
        closed(&with(&[3], away), Unmet::CopiesMissing(1));
        // With the others deleted there is nothing left, card or not.
        for file in &mut facts.files[1..] {
            file.state = FileState::DeletedFromCard;
        }
        stays(&mut facts.files[0]);
        facts.card = Card::Away;
        let done = Gate::Done {
            deleted: 139,
            stay: 1,
        };
        assert_eq!(gate(&facts), done);
        facts.files[0].stays = false;
        closed(&gate(&facts), Unmet::CardAway);
    }

    #[test]
    fn condition_1_the_import_came_to_its_end() {
        let mut stopped = facts();
        stopped.finished = false;
        closed(&gate(&stopped), Unmet::NotFinished(0));
        closed(
            &with(&[0, 1], |f| f.state = FileState::Pending),
            Unmet::NotFinished(2),
        );
        closed(
            &with(&[7], |f| f.state = FileState::Copied),
            Unmet::NotFinished(1),
        );
    }

    #[test]
    fn condition_2_no_file_was_left_out() {
        for issue in ["source: EIO", "empty", "abandoned"] {
            let left_out = |f: &mut FileFacts| {
                f.state = FileState::Error;
                f.sha1 = None;
                f.issue = Some(issue.to_owned());
                f.copy_in_place = false;
            };
            closed(&with(&[139], left_out), Unmet::Failed(1));
            closed(&with(&[0, 1, 2], left_out), Unmet::Failed(3));
        }
    }

    #[test]
    fn condition_3_no_file_has_a_warning() {
        let warned = |f: &mut FileFacts| f.issue = Some("time_not_kept".to_owned());
        closed(&with(&[5], warned), Unmet::Warned(1));
        closed(&with(&[5, 6], warned), Unmet::Warned(2));
        // Also of one uploaded, and of one deleted before it was known.
        for state in [FileState::Uploaded, FileState::DeletedFromCard] {
            let warned = |f: &mut FileFacts| {
                f.state = state;
                f.issue = Some("sidecar: EIO".to_owned());
            };
            closed(&with(&[5], warned), Unmet::Warned(1));
        }
    }

    #[test]
    fn condition_4_each_file_has_a_confirmed_copy() {
        closed(&with(&[9], |f| f.sha1 = None), Unmet::Unconfirmed(1));
        for sum in ["", "da39a3ee", &"g".repeat(40)] {
            let without = |f: &mut FileFacts| f.sha1 = Some(sum.to_owned());
            closed(&with(&[9, 10], without), Unmet::Unconfirmed(2));
        }
        // One that was not the copy any more closes it for good.
        let changed = |f: &mut FileFacts| f.issue = Some(COPY_CHANGED.to_owned());
        closed(&with(&[9], changed), Unmet::Unconfirmed(1));
    }

    #[test]
    fn condition_5_the_card_was_as_planned() {
        closed(&with(&[0], |f| f.source_changed = true), Unmet::CardChanged);
        // Also when the file was copied all the same, or is deleted.
        let deleted = |f: &mut FileFacts| {
            f.state = FileState::DeletedFromCard;
            f.source_changed = true;
        };
        closed(&with(&[0], deleted), Unmet::CardChanged);
    }

    #[test]
    fn condition_6_the_card_is_there_and_can_be_written_to() {
        let card = |card| gate(&Facts { card, ..facts() });
        closed(&card(Card::Away), Unmet::CardAway);
        closed(&card(Card::ReadOnly), Unmet::CardReadOnly);
        assert!(is_open(&card(Card::Writable)));
    }

    #[test]
    fn condition_7_each_copy_is_in_its_place() {
        let away = |f: &mut FileFacts| f.copy_in_place = false;
        closed(&with(&[1], away), Unmet::CopiesMissing(1));
        closed(&with(&[1, 2], away), Unmet::CopiesMissing(2));
        let uploaded = |f: &mut FileFacts| {
            f.state = FileState::Uploaded;
            f.copy_in_place = false;
        };
        closed(&with(&[1], uploaded), Unmet::CopiesMissing(1));
    }

    #[test]
    fn condition_8_each_file_is_uploaded_when_that_was_asked_for() {
        let asked = |uploaded: usize| {
            let mut facts = facts();
            facts.after_upload = true;
            for file in &mut facts.files[..uploaded] {
                file.state = FileState::Uploaded;
                file.uploaded = true;
            }
            gate(&facts)
        };
        closed(&asked(0), Unmet::NotUploaded(140));
        closed(&asked(139), Unmet::NotUploaded(1));
        assert!(is_open(&asked(140)));
    }

    /// Of the files not on the server, those whose upload failed, or that
    /// are in its trash, are not uploaded by themselves (D87): they are
    /// told apart from those that wait.
    #[test]
    fn condition_8_tells_a_file_that_was_not_uploaded_from_one_that_waits() {
        let mut facts = facts();
        facts.after_upload = true;
        for file in &mut facts.files[..137] {
            file.state = FileState::Uploaded;
            file.uploaded = true;
        }
        for file in &mut facts.files[137..139] {
            file.upload_failed = true;
        }
        let unmet = vec![Unmet::NotUploaded(1), Unmet::UploadFailed(2)];
        assert_eq!(gate(&facts), Gate::Closed(unmet));
        facts.files[139].upload_failed = true;
        closed(&gate(&facts), Unmet::UploadFailed(3));
        facts.after_upload = false;
        assert!(is_open(&gate(&facts)));
    }
}
