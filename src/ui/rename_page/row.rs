// SPDX-License-Identifier: GPL-3.0-or-later

//! A row of the table of renaming: a kit of files, as the plan has it now.

use std::cell::RefCell;

use gtk::glib;
use gtk::subclass::prelude::*;

use crate::scan::Kind;
use crate::thumbs::ThumbKey;

/// How a note looks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum Level {
    /// It changes nothing.
    #[default]
    Quiet,
    /// It may be renamed, but it is to be looked at.
    Warning,
    /// It is not renamed.
    Error,
}

impl Level {
    /// The style class of a note of this level.
    pub(crate) fn class(self) -> &'static str {
        match self {
            Self::Quiet => "dimmed",
            Self::Warning => "warning",
            Self::Error => "error",
        }
    }
}

/// What a row shows.
#[derive(Clone, Debug, Default)]
pub(crate) struct RowData {
    /// The main file, by its place among the files that were looked at.
    pub(crate) file: usize,
    pub(crate) kind: Option<Kind>,
    pub(crate) thumb: Option<ThumbKey>,
    /// Its name now, with its folder in the folder renamed in.
    pub(crate) old: String,
    /// Its new name; none when it gets none.
    pub(crate) new: Option<String>,
    /// When it was taken, for people; a date of the file with `~`.
    pub(crate) date: String,
    /// For sorting by date.
    pub(crate) sort_date: String,
    /// What is told of it, the most serious first.
    pub(crate) notes: Vec<(String, Level)>,
    pub(crate) selected: bool,
}

impl RowData {
    pub(crate) fn level(&self) -> Level {
        self.notes
            .iter()
            .map(|(_, level)| *level)
            .max()
            .unwrap_or_default()
    }

    /// The notes in one line.
    pub(crate) fn notes_text(&self) -> String {
        let texts: Vec<&str> = self.notes.iter().map(|(text, _)| text.as_str()).collect();
        texts.join(" · ")
    }
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub(crate) struct RenameRow {
        pub(crate) data: RefCell<RowData>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for RenameRow {
        const NAME: &'static str = "HarvestRenameRow";
        type Type = super::RenameRow;
    }

    impl ObjectImpl for RenameRow {}
}

glib::wrapper! {
    pub(crate) struct RenameRow(ObjectSubclass<imp::RenameRow>);
}

impl RenameRow {
    pub(crate) fn new(data: RowData) -> Self {
        let row: Self = glib::Object::new();
        row.imp().data.replace(data);
        row
    }

    pub(crate) fn data(&self) -> std::cell::Ref<'_, RowData> {
        self.imp().data.borrow()
    }

    pub(crate) fn set_data(&self, data: RowData) {
        self.imp().data.replace(data);
    }

    pub(crate) fn update(&self, change: impl FnOnce(&mut RowData)) {
        change(&mut self.imp().data.borrow_mut());
    }
}
