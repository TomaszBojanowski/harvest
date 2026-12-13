// SPDX-License-Identifier: GPL-3.0-or-later
// From Kadr: src/metadata/parse.rs (e79beaa), adapted: the EXIF date as a LocalTime.

//! The date and time a photo or video was taken, as the clock of the camera
//! showed it (PLAN.md 4.4).
//!
//! A plain date and time without a time zone: EXIF stores the wall clock
//! of the camera, and a `glib::DateTime` in the local zone would move a
//! time that does not exist there (the hour skipped in spring).

use std::cmp::Ordering;

use gtk::glib;

#[derive(Clone, Debug)]
pub(crate) struct LocalTime {
    pub(crate) year: i32,
    pub(crate) month: u8,
    pub(crate) day: u8,
    pub(crate) hour: u8,
    pub(crate) minute: u8,
    pub(crate) second: u8,
    /// The digits of a fraction of a second as EXIF `SubSecTime*` has
    /// them: `832` is 0.832 s, `05` is 0.05 s.
    pub(crate) subsec: Option<String>,
}

impl LocalTime {
    /// EXIF `YYYY:MM:DD HH:MM:SS` with the digits of `SubSecTime*`. Empty
    /// or zeroed values (`0000:00:00 00:00:00`, blanks) give `None`; a bad
    /// fraction is left out.
    pub(crate) fn from_exif(datetime: &str, subsec: Option<&str>) -> Option<Self> {
        let b = datetime
            .trim_matches(|c: char| c.is_whitespace() || c == '\0')
            .as_bytes();
        if b.len() != 19 || b[4] != b':' || b[7] != b':' || !matches!(b[10], b' ' | b'T') {
            return None;
        }
        if b[13] != b':' || b[16] != b':' {
            return None;
        }
        let num = |r: std::ops::Range<usize>| -> Option<u32> {
            let part = std::str::from_utf8(&b[r]).ok()?;
            part.bytes()
                .all(|c| c.is_ascii_digit())
                .then(|| part.parse().ok())?
        };
        let time = Self {
            year: num(0..4)? as i32,
            month: num(5..7)? as u8,
            day: num(8..10)? as u8,
            hour: num(11..13)? as u8,
            minute: num(14..16)? as u8,
            second: num(17..19)? as u8,
            subsec: subsec.and_then(subseconds),
        };
        time.is_valid().then_some(time)
    }

    /// `secs` seconds since 1970 (UTC) as a clock in `zone` showed them.
    pub(crate) fn from_unix(secs: i64, zone: &glib::TimeZone) -> Option<Self> {
        let time = glib::DateTime::from_unix_utc(secs)
            .ok()?
            .to_timezone(zone)
            .ok()?;
        Some(Self {
            year: time.year(),
            month: time.month() as u8,
            day: time.day_of_month() as u8,
            hour: time.hour() as u8,
            minute: time.minute() as u8,
            second: time.second() as u8,
            subsec: None,
        })
    }

    /// The clock `seconds` later, or earlier when they are negative: over
    /// midnight, the end of a month and a leap day, with no time zone. The
    /// fraction stays. `None` outside the years of four digits.
    pub(crate) fn shifted(&self, seconds: i64) -> Option<Self> {
        let all = self.clock_seconds().checked_add(seconds)?;
        let (year, month, day) = civil_from_days(all.div_euclid(86_400))?;
        let of_day = all.rem_euclid(86_400);
        Some(Self {
            year,
            month,
            day,
            hour: (of_day / 3_600) as u8,
            minute: (of_day / 60 % 60) as u8,
            second: (of_day % 60) as u8,
            subsec: self.subsec.clone(),
        })
    }

    /// The seconds of the clock since a day long ago: only the difference
    /// of two of them counts.
    pub(crate) fn clock_seconds(&self) -> i64 {
        let days = days_from_civil(
            i64::from(self.year),
            i64::from(self.month),
            i64::from(self.day),
        );
        days * 86_400
            + i64::from(self.hour) * 3_600
            + i64::from(self.minute) * 60
            + i64::from(self.second)
    }

    fn is_valid(&self) -> bool {
        self.year > 0
            && (1..=12).contains(&self.month)
            && (1..=31).contains(&self.day)
            && self.hour < 24
            && self.minute < 60
            && self.second <= 60
    }

    /// The day of the week, 1 to 7 from Monday on.
    pub(crate) fn weekday(&self) -> u8 {
        // Sakamoto's method: 0 is Sunday.
        const MONTHS: [i32; 12] = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
        let year = self.year - i32::from(self.month < 3);
        let month = MONTHS[usize::from(self.month) - 1];
        let day = year + year / 4 - year / 100 + year / 400 + month + i32::from(self.day);
        match u8::try_from(day.rem_euclid(7)) {
            Ok(day) if day > 0 => day,
            _ => 7,
        }
    }

    fn nanos(&self) -> u32 {
        self.subsec.as_deref().map_or(0, |digits| {
            let value: u32 = digits.parse().unwrap_or(0);
            value * 10u32.pow(9 - digits.len() as u32)
        })
    }

    fn key(&self) -> (i32, u8, u8, u8, u8, u8, u32) {
        (
            self.year,
            self.month,
            self.day,
            self.hour,
            self.minute,
            self.second,
            self.nanos(),
        )
    }

    /// `2026-10-07 20:03:04.832`
    pub(crate) fn iso(&self) -> String {
        let mut s = format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
            self.year, self.month, self.day, self.hour, self.minute, self.second
        );
        if let Some(subsec) = &self.subsec {
            s.push('.');
            s.push_str(subsec);
        }
        s
    }
}

/// The number of the day of a date of the Gregorian calendar, 1 January
/// 1970 being 0 (the algorithm of Howard Hinnant).
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let month_from_march = (month + 9) % 12;
    let day_of_year = (153 * month_from_march + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// The year, the month and the day `days` after the first of January 1970,
/// in the years of four digits (the inverse of [`days_from_civil`]).
fn civil_from_days(days: i64) -> Option<(i32, u8, u8)> {
    // The years start in March, so that a leap day is the last of one; an
    // era is 400 of them.
    let days = days.checked_add(719_468)?;
    let era = days.div_euclid(146_097);
    let of_era = days.rem_euclid(146_097);
    let year_of_era = (of_era - of_era / 1_460 + of_era / 36_524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * of_year + 2) / 153;
    let day = of_year - (153 * shifted_month + 2) / 5 + 1;
    let month = if shifted_month < 10 {
        shifted_month + 3
    } else {
        shifted_month - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (1..=9999).contains(&year).then_some(())?;
    Some((i32::try_from(year).ok()?, month as u8, day as u8))
}

/// The digits of EXIF `SubSecTime*`, at most nine of them.
fn subseconds(s: &str) -> Option<String> {
    let s = s.trim_matches(|c: char| c.is_whitespace() || c == '\0');
    (!s.is_empty() && s.len() <= 9 && s.bytes().all(|c| c.is_ascii_digit())).then(|| s.to_owned())
}

/// The same moment, whatever the number of digits of the fraction.
impl PartialEq for LocalTime {
    fn eq(&self, other: &Self) -> bool {
        self.key() == other.key()
    }
}

impl Eq for LocalTime {}

impl PartialOrd for LocalTime {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for LocalTime {
    fn cmp(&self, other: &Self) -> Ordering {
        self.key().cmp(&other.key())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn exif(s: &str) -> Option<String> {
        LocalTime::from_exif(s, None).map(|t| t.iso())
    }

    /// As GLib has it, over leap years and the turn of a century.
    #[test]
    fn the_day_of_the_week_starts_on_monday() {
        for (year, month, day) in [
            (2026, 3, 5),
            (2026, 1, 1),
            (2024, 2, 29),
            (2024, 12, 31),
            (2000, 2, 29),
            (1999, 12, 31),
            (2100, 3, 1),
            (2026, 8, 23),
        ] {
            let date = glib::DateTime::from_local(year, month, day, 12, 0, 0.0).unwrap();
            let time =
                LocalTime::from_exif(&format!("{year:04}:{month:02}:{day:02} 12:00:00"), None);
            let weekday = i32::from(time.unwrap().weekday());
            assert_eq!(weekday, date.day_of_week(), "{year}-{month}-{day}");
        }
    }

    #[test]
    fn exif_dates() {
        assert_eq!(
            exif("2026:10:07 20:03:04").as_deref(),
            Some("2026-10-07 20:03:04")
        );
        assert_eq!(
            exif(" 2026:10:07 20:03:04\0").as_deref(),
            Some("2026-10-07 20:03:04")
        );
        for bad in [
            "",
            "0000:00:00 00:00:00",
            "    :  :     :  :  ",
            "2026-10-07 20:03:04",
            "2026:10:07 20:03:04 junk",
            "2026:13:01 00:00:00",
            "2026:01:01 24:00:00",
            "2026:0a:01 00:00:00",
        ] {
            assert_eq!(exif(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn a_fraction_of_a_second_is_kept_as_written() {
        let time = LocalTime::from_exif("2026:10:07 20:03:04", Some(" 832\0")).unwrap();
        assert_eq!(time.iso(), "2026-10-07 20:03:04.832");
        for bad in ["", "8a", "1234567890"] {
            let time = LocalTime::from_exif("2026:10:07 20:03:04", Some(bad)).unwrap();
            assert_eq!(time.subsec, None, "{bad:?}");
        }
    }

    #[test]
    fn times_are_ordered_by_the_fraction_too() {
        let at = |subsec| LocalTime::from_exif("2026:10:07 20:03:04", subsec).unwrap();
        assert!(at(Some("05")) < at(Some("5")));
        assert!(at(Some("832")) < at(Some("9")));
        assert!(at(None) < at(Some("001")));
        assert_eq!(at(Some("5")), at(Some("500")));
        let later = LocalTime::from_exif("2026:10:07 20:03:05", None).unwrap();
        assert!(at(Some("999")) < later);
    }

    #[test]
    fn a_shifted_clock_goes_by_the_calendar() {
        let shifted = |from: &str, by: i64| {
            LocalTime::from_exif(from, Some("832"))
                .unwrap()
                .shifted(by)
                .map(|t| t.iso())
        };
        for (from, by, to) in [
            ("2026:10:25 09:05:12", 90, "2026-10-25 09:06:42.832"),
            // The hour a zone has twice on this day is no more than an hour.
            ("2026:10:25 01:30:00", 7_200, "2026-10-25 03:30:00.832"),
            ("2026:12:31 23:59:30", 60, "2027-01-01 00:00:30.832"),
            ("2027:01:01 00:00:30", -60, "2026-12-31 23:59:30.832"),
            ("2024:02:28 23:30:00", 3_600, "2024-02-29 00:30:00.832"),
            ("2026:02:28 23:30:00", 3_600, "2026-03-01 00:30:00.832"),
            ("2024:03:01 00:00:00", -1, "2024-02-29 23:59:59.832"),
            ("2100:02:28 12:00:00", 86_400, "2100-03-01 12:00:00.832"),
            // A clock that went back to its first day: 98 689 hours.
            (
                "2015:01:01 00:00:00",
                355_280_400,
                "2026-04-05 01:00:00.832",
            ),
            // As EXIF may have a leap second.
            ("2016:12:31 23:59:60", 1, "2017-01-01 00:00:01.832"),
        ] {
            assert_eq!(shifted(from, by).as_deref(), Some(to), "{from} {by}");
        }
        for by in [i64::MAX, i64::MIN, 300_000_000_000, -70_000_000_000] {
            assert_eq!(shifted("2026:10:25 09:05:12", by), None, "{by}");
        }
    }

    /// Every day of 800 years and back: no day is left out or comes twice.
    #[test]
    fn each_day_of_the_calendar_follows_another() {
        let mut day = LocalTime::from_exif("1900:01:01 12:00:00", None).unwrap();
        let date = |t: &LocalTime| (t.year, t.month, t.day);
        for _ in 0..2 * 146_097 {
            let next = day.shifted(86_400).unwrap();
            assert!(date(&next) > date(&day), "{} {}", day.iso(), next.iso());
            assert_eq!(next.clock_seconds() - day.clock_seconds(), 86_400);
            assert_eq!(next.shifted(-86_400), Some(day));
            day = next;
        }
        assert_eq!(day.iso(), "2700-01-01 12:00:00");
    }

    #[test]
    fn utc_becomes_the_time_of_the_zone() {
        let warsaw = glib::TimeZone::from_identifier(Some("Europe/Warsaw")).unwrap();
        // The video of the Lumix S5II: mvhd 09:37:13 UTC, EXIF 11:37:13 +02:00.
        let summer = LocalTime::from_unix(1_791_538_633, &warsaw).unwrap();
        assert_eq!(summer.iso(), "2026-10-09 11:37:13");
        // After 25 October Poland is an hour ahead of UTC, not two.
        let winter = LocalTime::from_unix(1_796_126_400, &warsaw).unwrap();
        assert_eq!(winter.iso(), "2026-12-01 13:00:00");
    }
}
