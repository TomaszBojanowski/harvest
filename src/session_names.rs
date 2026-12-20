// SPDX-License-Identifier: GPL-3.0-or-later

//! The names offered for a session of an import (PLAN.md 4.3): those given
//! to sessions before, the latest first, each once. A name with the day of
//! the session it was given to in it, “A walk, October 25, 2026”, is offered
//! with the day of the session it would go to now.

use crate::dates::LocalTime;

/// A name given to a session before, and the days of its photos and videos
/// in the latest import that had it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct NameUsed {
    pub(crate) name: String,
    pub(crate) days: Vec<LocalTime>,
}

/// At most `most` names of `used` for a session of `day`; without a day, as
/// they were given. `written` writes a day as people do, with its year.
pub(crate) fn offered(
    used: &[NameUsed],
    day: Option<&LocalTime>,
    most: usize,
    written: impl Fn(&LocalTime) -> String,
) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for used in used {
        let name = day
            .and_then(|day| with_day(used, day, &written))
            .unwrap_or_else(|| used.name.clone());
        if names.len() < most && !names.contains(&name) {
            names.push(name);
        }
    }
    names
}

/// The name with `day` in the place of a day of its own session, if it has
/// one in it: as people write it, or as 2026-10-25. Any other date in a
/// name is a part of it.
fn with_day(
    used: &NameUsed,
    day: &LocalTime,
    written: impl Fn(&LocalTime) -> String,
) -> Option<String> {
    let name = &used.name;
    used.days.iter().find_map(|old| {
        replaced(name, &written(old), &written(day))
            .or_else(|| replaced(name, &iso_day(old), &iso_day(day)))
    })
}

fn iso_day(day: &LocalTime) -> String {
    format!("{:04}-{:02}-{:02}", day.year, day.month, day.day)
}

/// `name` with `new` for `old`, unless that is a part of a longer number:
/// “3 May 2026” is not in “13 May 2026”.
fn replaced(name: &str, old: &str, new: &str) -> Option<String> {
    let digit = |c: Option<char>| c.is_some_and(|c| c.is_ascii_digit());
    let (at, _) = name.match_indices(old).find(|(at, _)| {
        !digit(name[..*at].chars().next_back()) && !digit(name[at + old.len()..].chars().next())
    })?;
    Some(format!("{}{new}{}", &name[..at], &name[at + old.len()..]))
}

#[cfg(test)]
mod tests {
    use super::*;

    const MONTHS: [&str; 12] = [
        "stycznia",
        "lutego",
        "marca",
        "kwietnia",
        "maja",
        "czerwca",
        "lipca",
        "sierpnia",
        "września",
        "października",
        "listopada",
        "grudnia",
    ];

    fn day(month: u8, day: u8) -> LocalTime {
        LocalTime::from_exif(&format!("2026:{month:02}:{day:02} 10:00:00"), None).unwrap()
    }

    fn written(day: &LocalTime) -> String {
        let month = MONTHS[usize::from(day.month) - 1];
        format!("{} {month} {}", day.day, day.year)
    }

    fn used(name: &str, days: &[LocalTime]) -> NameUsed {
        NameUsed {
            name: name.to_owned(),
            days: days.to_vec(),
        }
    }

    #[test]
    fn a_name_is_offered_with_the_day_of_the_session_it_goes_to() {
        let offer = |name: &str, days: &[LocalTime]| {
            offered(&[used(name, days)], Some(&day(12, 20)), 6, written).remove(0)
        };
        let own = [day(12, 13)];
        for (name, now) in [
            (
                "Spacer z Misią 13 grudnia 2026",
                "Spacer z Misią 20 grudnia 2026",
            ),
            ("13 grudnia 2026, Hel", "20 grudnia 2026, Hel"),
            ("2026-12-13 Hel", "2026-12-20 Hel"),
            ("Hel", "Hel"),
            // Not the day of its session: a part of the name.
            ("Po 11 listopada 2026", "Po 11 listopada 2026"),
            // Nor a part of a longer number.
            ("Nr 113 grudnia 2026", "Nr 113 grudnia 2026"),
            ("2026-12-135", "2026-12-135"),
        ] {
            assert_eq!(offer(name, &own), now);
        }
        assert_eq!(
            offer("Spacer 13 grudnia 2026", &[day(12, 3)]),
            "Spacer 13 grudnia 2026"
        );
        // Over midnight: either day.
        assert_eq!(
            offer("Noc 14 grudnia 2026", &[day(12, 13), day(12, 14)]),
            "Noc 20 grudnia 2026"
        );
        assert_eq!(
            offer("Spacer 13 grudnia 2026", &[]),
            "Spacer 13 grudnia 2026"
        );
    }

    #[test]
    fn names_that_differ_only_in_their_day_are_one() {
        let walks = [
            used("Spacer z Misią 19 grudnia 2026", &[day(12, 19)]),
            used("Hel", &[day(12, 18)]),
            used("Spacer z Misią 13 grudnia 2026", &[day(12, 13)]),
            used("Spacer z Misią 28 listopada 2026", &[day(11, 28)]),
            used("Gdynia", &[day(11, 1)]),
        ];
        let names = |day: Option<&LocalTime>, most| offered(&walks, day, most, written);
        assert_eq!(
            names(Some(&day(12, 20)), 6),
            ["Spacer z Misią 20 grudnia 2026", "Hel", "Gdynia"]
        );
        // As many as fit are counted once they are one.
        assert_eq!(
            names(Some(&day(12, 20)), 2),
            ["Spacer z Misią 20 grudnia 2026", "Hel"]
        );
        // For the photos without a date, as they were given.
        assert_eq!(names(None, 6).len(), 5);
        assert_eq!(names(None, 1), ["Spacer z Misią 19 grudnia 2026"]);
    }
}
