// SPDX-License-Identifier: GPL-3.0-or-later

mod gate_card;
mod immich_text;
mod import_panel;
mod import_progress;
mod import_summary;
mod large_preview;
mod path_preview;
mod preferences;
mod preview;
mod rename_page;
mod smooth_bar;
mod thumbnails;
mod tile;
mod upload_group;
mod window;

pub(crate) use window::HarvestWindow;

use adw::prelude::*;
use gettextrs::gettext;
use gtk::glib;
use rusqlite::ErrorCode;

use crate::clock_shift;
use crate::db::DbError;

/// A row of a file with how it went: its name, what happened, more of it in
/// a tooltip and for a screen reader, and an icon of `class`, which a
/// screen reader passes over.
pub(crate) fn marked_row(
    title: &str,
    subtitle: &str,
    detail: Option<&str>,
    icon: &str,
    class: &str,
) -> adw::ActionRow {
    let row = adw::ActionRow::builder()
        .title(glib::markup_escape_text(title).as_str())
        .subtitle(glib::markup_escape_text(subtitle).as_str())
        .build();
    if let Some(detail) = detail {
        row.set_tooltip_text(Some(detail));
        row.upcast_ref::<gtk::Widget>()
            .update_property(&[gtk::accessible::Property::Description(detail)]);
    }
    let image = gtk::Image::from_icon_name(icon);
    image.add_css_class(class);
    image.set_accessible_role(gtk::AccessibleRole::Presentation);
    row.add_prefix(&image);
    row
}

/// How long an import takes or took: “40 s”, “2 min”, “2 min 5 s”, then
/// hours and minutes, “1 h 5 min”.
pub(crate) fn time_text(seconds: u64) -> String {
    if seconds < 60 {
        // Translators: how long an import takes.
        gettext("{seconds} s").replace("{seconds}", &seconds.to_string())
    } else if seconds < 3600 && seconds.is_multiple_of(60) {
        // Translators: how long an import takes, in minutes.
        gettext("{minutes} min").replace("{minutes}", &(seconds / 60).to_string())
    } else if seconds < 3600 {
        // Translators: how long an import takes.
        gettext("{minutes} min {seconds} s")
            .replace("{minutes}", &(seconds / 60).to_string())
            .replace("{seconds}", &(seconds % 60).to_string())
    } else {
        // Translators: how long an import takes, in hours and minutes.
        gettext("{hours} h {minutes} min")
            .replace("{hours}", &(seconds / 3600).to_string())
            .replace("{minutes}", &(seconds % 3600 / 60).to_string())
    }
}

/// “Clock of DC-S5M2 shifted by +00:01:30”: the clock of `camera` is
/// corrected by `by` seconds (D79).
pub(crate) fn shift_text(camera: &str, by: i64) -> String {
    // Translators: {model} is the model of a camera, {shift} what its clock
    // is corrected by, such as “+00:01:30”: hours, minutes and seconds.
    gettext("Clock of {model} shifted by {shift}")
        .replace("{shift}", &clock_shift::text(by))
        .replace("{model}", camera)
}

/// The folder an import is from or goes to is not there now.
pub(crate) fn folder_away_text(folder: &str) -> String {
    gettext("Folder “{source}” is not available.").replace("{source}", folder)
}

/// `n` as the number by which `ngettext` picks a plural form; one past
/// `u32::MAX` takes the form of the largest.
pub(crate) fn count(n: impl TryInto<u32>) -> u32 {
    n.try_into().unwrap_or(u32::MAX)
}

/// What the system said, as a sentence of the window tells it: its words
/// without the number of the error, as in “Permission denied (os error 13)”,
/// which nobody reading it needs. The whole of it goes to the log of debug.
pub(crate) fn system_said(said: &impl std::fmt::Display) -> String {
    let said = said.to_string();
    glib::g_debug!("harvest", "said by the system: {said}");
    without_error_numbers(&said)
}

/// What is wrong with the database, as the end of a sentence.
pub(crate) fn database_said(error: &DbError) -> String {
    match error {
        // Translators: why the Log cannot be read: an older version of the
        // app was installed again; it goes on after a colon.
        DbError::TooNew { .. } => gettext("it was made by a newer version of Harvest"),
        DbError::Sqlite(e) => match e.sqlite_error_code() {
            // Translators: why the Log cannot be read or written; it goes on
            // after a colon.
            Some(ErrorCode::DiskFull) => gettext("the disk is full"),
            Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked) => {
                // Translators: as above.
                gettext("the database is in use by another program")
            }
            Some(ErrorCode::CannotOpen | ErrorCode::ReadOnly | ErrorCode::PermissionDenied) => {
                // Translators: as above.
                gettext("the database file cannot be opened or written to")
            }
            Some(ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase) => {
                // Translators: as above.
                gettext("the database file is damaged")
            }
            _ => system_said(error),
        },
        _ => system_said(error),
    }
}

pub(crate) fn cannot_write_text(error: &DbError) -> String {
    // Translators: {reason} says why the database, which the Log shows,
    // cannot be written.
    gettext("Cannot write to the Log: {reason}").replace("{reason}", &database_said(error))
}

/// `text` without each “ (os error N)” in it.
fn without_error_numbers(text: &str) -> String {
    const MARK: &str = " (os error ";
    let mut kept = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(MARK) {
        let after = &rest[at + MARK.len()..];
        let digits = after.chars().take_while(char::is_ascii_digit).count();
        if digits > 0 && after[digits..].starts_with(')') {
            kept.push_str(&rest[..at]);
            rest = &after[digits + 1..];
        } else {
            kept.push_str(&rest[..=at]);
            rest = &rest[at + 1..];
        }
    }
    kept.push_str(rest);
    kept
}

/// Once `panel`, just opened in a bottom sheet, is on screen, the keyboard
/// focus goes to its first widget, unless it is in it already: Escape
/// closes the sheet only from there, and Tab goes through the panel, not
/// through what is under it.
pub(crate) fn focus_sheet_panel(panel: &gtk::Widget) {
    let target = panel.clone();
    thumbnails::after_next_frame(panel, move || {
        let focus = target.root().and_then(|root| root.focus());
        if !target.is_mapped() || focus.is_some_and(|f| f.is_ancestor(&target)) {
            return;
        }
        if !target.child_focus(gtk::DirectionType::TabForward) {
            forget_focus(&target);
            target.child_focus(gtk::DirectionType::TabForward);
        }
    });
}

/// Forgets which child had the focus last, in `widget` and all under it:
/// GTK moves the focus first to that child, and to nothing when it is
/// hidden since.
pub(crate) fn forget_focus(widget: &gtk::Widget) {
    widget.set_focus_child(None::<&gtk::Widget>);
    let mut child = widget.first_child();
    while let Some(c) = child {
        forget_focus(&c);
        child = c.next_sibling();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_wrong_with_the_database_is_said_in_words_of_the_app() {
        use rusqlite::ffi;
        let said = |code| {
            let error = rusqlite::Error::SqliteFailure(ffi::Error::new(code), None);
            database_said(&DbError::Sqlite(error))
        };
        assert_eq!(said(ffi::SQLITE_FULL), "the disk is full");
        for code in [ffi::SQLITE_BUSY, ffi::SQLITE_LOCKED] {
            assert_eq!(said(code), "the database is in use by another program");
        }
        for code in [ffi::SQLITE_CANTOPEN, ffi::SQLITE_READONLY, ffi::SQLITE_PERM] {
            let text = "the database file cannot be opened or written to";
            assert_eq!(said(code), text);
        }
        for code in [ffi::SQLITE_CORRUPT, ffi::SQLITE_NOTADB] {
            assert_eq!(said(code), "the database file is damaged");
        }
        assert_eq!(
            cannot_write_text(&DbError::TooNew { found: 99 }),
            "Cannot write to the Log: it was made by a newer version of Harvest"
        );
    }

    #[test]
    fn the_number_of_an_error_of_the_system_is_left_out() {
        for (said, told) in [
            ("Brak dostępu (os error 13)", "Brak dostępu"),
            (
                "cannot read the source: Input/output error (os error 5); again (os error 28)",
                "cannot read the source: Input/output error; again",
            ),
            ("database is locked", "database is locked"),
            (
                "a (os error x) b (os error 2",
                "a (os error x) b (os error 2",
            ),
            ("", ""),
        ] {
            assert_eq!(system_said(&said), told, "{said}");
        }
    }
}
