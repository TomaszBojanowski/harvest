// SPDX-License-Identifier: GPL-3.0-or-later

//! The time of day of a shot as GNOME shows a time of day (D32): with a
//! 24-hour or a 12-hour clock, as GNOME is set
//! (`org.gnome.desktop.interface` `clock-format`), in the formats GNOME
//! uses, translated: “09:05” in English, “09∶05” with U+2236 RATIO in
//! Polish, as in the Polish translations of GNOME. A tile has no room for
//! AM or PM at 360 px: with a 12-hour clock it shows the time without them,
//! and the session header, the tooltip and the name for a screen reader
//! have them. The tooltip also has the seconds, which tell the shots of a
//! burst apart.

use gettextrs::gettext;
use gtk::prelude::*;
use gtk::{gio, glib};

use crate::dates::LocalTime;

/// The time of day of `time`, with the clock GNOME is set to.
pub(super) fn clock_text(time: &LocalTime) -> String {
    formatted(time, &clock_format(twelve_hours()))
}

/// The time of day of `time` on a tile, with the clock GNOME is set to.
pub(super) fn tile_clock_text(time: &LocalTime) -> String {
    formatted(time, &tile_format(twelve_hours()))
}

/// The time of day of `time` with seconds, for a tooltip, with the clock
/// GNOME is set to.
pub(super) fn seconds_clock_text(time: &LocalTime) -> String {
    formatted(time, &seconds_format(twelve_hours()))
}

/// “Jun 13, 2026, 17:43:45”: when a photo was taken, in the table of
/// renaming: the day with the month short, so that it fits on one line in
/// a window of the size the app starts with, and the time with seconds,
/// which tell it from the name it gets, with the clock GNOME is set to
/// (D68).
pub(crate) fn taken_text(time: &LocalTime) -> String {
    taken_with(time, twelve_hours())
}

fn taken_with(time: &LocalTime, twelve: bool) -> String {
    format!(
        "{}, {}",
        short_day(time),
        formatted(time, &seconds_format(twelve))
    )
}

/// The day of `time` in `format`, in the codes of g_date_time_format(); the
/// day as ISO 8601 when it cannot be shown.
pub(crate) fn day_text(time: &LocalTime, format: &str) -> String {
    // The clock of the camera has no zone: the day is shown as it is.
    glib::DateTime::from_utc(
        time.year,
        i32::from(time.month),
        i32::from(time.day),
        12,
        0,
        0.0,
    )
    .and_then(|date| date.format(format))
    .map_or_else(|_| time.iso(), |s| s.to_string())
}

/// `text` with a capital first letter: a day of the week or a month that
/// starts a header, “Sobota”, not “sobota”.
pub(crate) fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    })
}

/// The year of today: a date of it goes without the year (D26).
pub(crate) fn this_year() -> i32 {
    glib::DateTime::now_local().map_or(0, |now| now.year())
}

/// “November 25, 2026”: a day with its year, in the Log.
pub(crate) fn day_with_year(date: &glib::DateTime) -> String {
    date.format(&day_with_year_format())
        .map(|s| s.to_string())
        .unwrap_or_default()
}

/// The same of the clock of a camera, in the name of a session.
pub(crate) fn day_of_name(time: &LocalTime) -> String {
    day_text(time, &day_with_year_format())
}

fn day_with_year_format() -> String {
    // Translators: a day with its year, in the title of the details of an
    // import in the Log and in the names offered for a session, in the codes
    // of g_date_time_format(): in Polish “%-d %B %Y”.
    gettext("%B %-d, %Y")
}

/// “Nov 25, 2026”: a day with its year and the month short, in the table
/// of renaming, in the import panel and in the title of a narrow window.
pub(crate) fn short_day(time: &LocalTime) -> String {
    // Translators: a day with its year and the month short, in the table of
    // renaming, for a session of another year in the import panel and in the
    // title of the details of an import in the Log in a narrow window, in
    // the codes of g_date_time_format(): in Polish “%-d %b %Y”.
    day_text(time, &gettext("%b %-d, %Y"))
}

fn clock_format(twelve: bool) -> String {
    if twelve {
        // Translators: the time of day of a photo or video with a 12-hour
        // clock, in the codes of g_date_time_format(), as in GNOME: in
        // Polish “%-l∶%M %p”, with U+2236 RATIO instead of the colon.
        gettext("%l:%M %p")
    } else {
        // Translators: the time of day of a photo or video with a 24-hour
        // clock, in the codes of g_date_time_format(), as in GNOME: in
        // Polish “%H∶%M”, with U+2236 RATIO instead of the colon.
        gettext("%H:%M")
    }
}

fn tile_format(twelve: bool) -> String {
    if twelve {
        // Translators: the time of day on a small tile with a 12-hour
        // clock, without AM or PM, for which it has no room, in the codes
        // of g_date_time_format(): in Polish “%-l∶%M”, with U+2236 RATIO
        // instead of the colon.
        gettext("%l:%M")
    } else {
        clock_format(false)
    }
}

fn seconds_format(twelve: bool) -> String {
    if twelve {
        // Translators: the time of day with seconds in the tooltip of a
        // photo or video with a 12-hour clock, in the codes of
        // g_date_time_format(): in Polish “%-l∶%M∶%S %p”, with U+2236 RATIO
        // instead of both colons.
        gettext("%l:%M:%S %p")
    } else {
        // Translators: the time of day with seconds in the tooltip of a
        // photo or video with a 24-hour clock, in the codes of
        // g_date_time_format(): in Polish “%H∶%M∶%S”, with U+2236 RATIO
        // instead of both colons.
        gettext("%H:%M:%S")
    }
}

/// `time` in `format`, without the space a 12-hour clock puts before an
/// hour of one digit.
fn formatted(time: &LocalTime, format: &str) -> String {
    // The clock of the camera has no zone: the time is shown as it is.
    glib::DateTime::from_utc(
        time.year,
        i32::from(time.month),
        i32::from(time.day),
        i32::from(time.hour),
        i32::from(time.minute),
        f64::from(time.second),
    )
    .and_then(|date| date.format(format))
    .map_or_else(
        |_| format!("{:02}:{:02}", time.hour, time.minute),
        |s| s.trim().to_owned(),
    )
}

/// GNOME is set to a 12-hour clock. The tests use a 24-hour one, whatever
/// the computer is set to.
fn twelve_hours() -> bool {
    if cfg!(test) {
        return false;
    }
    thread_local! {
        static INTERFACE: Option<gio::Settings> = interface_settings();
    }
    INTERFACE.with(|settings| {
        settings
            .as_ref()
            .is_some_and(|s| s.string("clock-format") == "12h")
    })
}

/// The settings of the GNOME interface, when the computer has them.
fn interface_settings() -> Option<gio::Settings> {
    let id = "org.gnome.desktop.interface";
    let schema = gio::SettingsSchemaSource::default()?.lookup(id, true)?;
    schema
        .has_key("clock-format")
        .then(|| gio::Settings::new(id))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(hour: u8, minute: u8) -> LocalTime {
        LocalTime::from_exif(&format!("2026:10:25 {hour:02}:{minute:02}:00"), None).unwrap()
    }

    #[test]
    fn the_time_of_day_comes_in_the_formats_of_gnome() {
        assert_eq!(formatted(&at(9, 5), "%H:%M"), "09:05");
        assert_eq!(formatted(&at(9, 5), "%H∶%M"), "09∶05");
        // A 12-hour clock: no space before an hour of one digit.
        assert_eq!(formatted(&at(21, 5), "%l:%M %p"), "9:05 PM");
        assert_eq!(formatted(&at(10, 5), "%l:%M %p"), "10:05 AM");
        // A tile: the same without AM or PM, with a 12-hour clock only.
        assert_eq!(formatted(&at(21, 5), &clock_format(true)), "9:05 PM");
        assert_eq!(formatted(&at(21, 5), &tile_format(true)), "9:05");
        assert_eq!(formatted(&at(21, 5), &tile_format(false)), "21:05");
        // The tests run with a 24-hour clock, untranslated.
        assert_eq!(clock_text(&at(9, 5)), "09:05");
    }

    /// The table of renaming has the day with the month short, and the time
    /// with seconds with either clock.
    #[test]
    fn the_time_a_photo_was_taken_goes_by_the_clock() {
        let time = LocalTime::from_exif("2026:06:13 17:43:45", None).unwrap();
        assert_eq!(taken_with(&time, false), "Jun 13, 2026, 17:43:45");
        assert_eq!(taken_with(&time, true), "Jun 13, 2026, 5:43:45 PM");
        let morning = LocalTime::from_exif("2026:09:30 07:05:09", None).unwrap();
        assert_eq!(taken_with(&morning, false), "Sep 30, 2026, 07:05:09");
        assert_eq!(taken_with(&morning, true), "Sep 30, 2026, 7:05:09 AM");
        // The tests run with a 24-hour clock.
        assert_eq!(taken_text(&time), "Jun 13, 2026, 17:43:45");
    }

    #[test]
    fn a_tooltip_has_the_seconds_with_either_clock() {
        let time = LocalTime::from_exif("2026:10:25 21:05:12", None).unwrap();
        assert_eq!(seconds_clock_text(&time), "21:05:12");
        assert_eq!(formatted(&time, &seconds_format(true)), "9:05:12 PM");
        assert_eq!(formatted(&time, "%H∶%M∶%S"), "21∶05∶12");
    }
}
