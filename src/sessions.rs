// SPDX-License-Identifier: GPL-3.0-or-later

//! The shots of a source in sessions and rows (PLAN.md 4.2). A session ends
//! where the clock of the camera shows a longer break between two shots
//! than the preferences say, 90 minutes by default (D21); the time zone
//! does not count, as the camera keeps none. A time from the date of the
//! file counts as any other (D27).
//! The shots without a time make a session of their own, the last one.
//!
//! The window shows each session in rows of as many tiles as it has
//! columns (D17); the last row of a session may be shorter.

use std::ops::Range;

use crate::shots::Shot;

/// The most tiles in a row, as on the mockup.
pub(crate) const MAX_COLUMNS: usize = 6;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Session {
    /// A range of the shots of the source.
    pub(crate) shots: Range<usize>,
    /// Its shots have a time; only the last session may have none.
    pub(crate) dated: bool,
}

/// A row of tiles: some shots of one session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Row {
    pub(crate) session: usize,
    /// A range of the shots of the source.
    pub(crate) shots: Range<usize>,
}

/// The sessions of `shots`, which are in the order they were taken, those
/// without a time last. A break of more than `pause` seconds starts one.
pub(crate) fn sessions(shots: &[Shot], pause: i64) -> Vec<Session> {
    let time = |i: usize| shots[i].main.taken.as_ref().map(|t| t.time.clock_seconds());
    let mut sessions: Vec<Session> = Vec::new();
    for i in 0..shots.len() {
        let starts = match (i.checked_sub(1).map(time), time(i)) {
            (None, _) => true,
            (Some(Some(before)), Some(now)) => now - before > pause,
            (Some(before), now) => before.is_some() != now.is_some(),
        };
        if starts {
            sessions.push(Session {
                shots: i..i + 1,
                dated: time(i).is_some(),
            });
        } else if let Some(last) = sessions.last_mut() {
            last.shots.end = i + 1;
        }
    }
    sessions
}

/// The sessions once only the shots `kept`, in their order, are left: each
/// with those of its shots, under their new numbers; one with none goes.
/// A shot left out splits no session, as it would if they were made of the
/// shots left (D85).
pub(crate) fn of_kept(sessions: &[Session], kept: &[usize]) -> Vec<Session> {
    let before = |shot: usize| kept.partition_point(|k| *k < shot);
    (sessions.iter())
        .map(|session| Session {
            shots: before(session.shots.start)..before(session.shots.end),
            dated: session.dated,
        })
        .filter(|session| !session.shots.is_empty())
        .collect()
}

/// The rows of `sessions`, `columns` shots each but the last of a session.
pub(crate) fn rows(sessions: &[Session], columns: usize) -> Vec<Row> {
    let columns = columns.max(1);
    let mut rows = Vec::new();
    for (session, s) in sessions.iter().enumerate() {
        let mut start = s.shots.start;
        while start < s.shots.end {
            let end = (start + columns).min(s.shots.end);
            rows.push(Row {
                session,
                shots: start..end,
            });
            start = end;
        }
    }
    rows
}

/// The row that shows the shot `shot`.
pub(crate) fn row_of(rows: &[Row], shot: usize) -> Option<usize> {
    let row = rows.partition_point(|r| r.shots.end <= shot);
    rows.get(row)
        .filter(|r| r.shots.contains(&shot))
        .map(|_| row)
}

/// A key that moves the focus between the shots.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Move {
    /// To the shot before or after, across rows and sessions.
    Back,
    Forward,
    /// To the same column `n` rows up or down; in a shorter row, to its
    /// last shot.
    Up(usize),
    Down(usize),
    First,
    Last,
}

/// The shot the focus goes to from `shot` with `step`, in `rows`.
pub(crate) fn moved(rows: &[Row], shot: usize, step: Move) -> Option<usize> {
    let last = rows.last()?.shots.end.checked_sub(1)?;
    let row = row_of(rows, shot)?;
    let column = shot - rows[row].shots.start;
    let in_row = |r: usize| {
        let shots = &rows[r].shots;
        (shots.start + column).min(shots.end - 1)
    };
    Some(match step {
        Move::Back => shot.saturating_sub(1),
        Move::Forward => (shot + 1).min(last),
        Move::Up(n) => in_row(row.saturating_sub(n.max(1))),
        Move::Down(n) => in_row((row + n.max(1)).min(rows.len() - 1)),
        Move::First => 0,
        Move::Last => last,
    })
}

/// How many tiles of at least `tile` pixels, their margins included, fit
/// in `width` pixels: one at least, [`MAX_COLUMNS`] at most.
pub(crate) fn columns(width: i32, tile: i32) -> usize {
    let fit = usize::try_from(width / tile.max(1)).unwrap_or(0);
    fit.clamp(1, MAX_COLUMNS)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::time::Instant;

    use super::*;
    use crate::dates::LocalTime;
    use crate::on_disk::OnDisk;
    use crate::scan::{DateSource, Kind, MediaFile, Taken};
    use crate::shots;

    fn file(name: &str, kind: Kind, time: Option<&str>) -> MediaFile {
        MediaFile {
            path: PathBuf::from(format!("/card/DCIM/100/{name}")),
            name: name.to_owned(),
            kind,
            size: 1,
            mtime_ns: 0,
            taken: time
                .map(|t| Taken::new(LocalTime::from_exif(t, None).unwrap(), DateSource::Exif)),
            camera: None,
            duration: None,
            key: None,
            on_disk: OnDisk::New,
        }
    }

    fn photos(times: &[Option<&str>]) -> Vec<Shot> {
        let files: Vec<MediaFile> = times
            .iter()
            .enumerate()
            .map(|(i, t)| file(&format!("P{i:07}.JPG"), Kind::Photo, *t))
            .collect();
        shots::shots(&files, true)
    }

    fn ranges(sessions: &[Session]) -> Vec<Range<usize>> {
        sessions.iter().map(|s| s.shots.clone()).collect()
    }

    /// A break of the preferences by default.
    const PAUSE: i64 = 90 * 60;

    #[test]
    fn a_break_longer_than_that_of_the_preferences_starts_a_session() {
        let shots = photos(&[
            Some("2026:10:25 08:00:00"),
            Some("2026:10:25 09:30:00"),
            Some("2026:10:25 11:00:01"),
        ]);
        let starts = |minutes: i64| -> Vec<usize> {
            let found = sessions(&shots, minutes * 60);
            found.iter().map(|s| s.shots.start).collect()
        };
        assert_eq!(starts(5), [0, 1, 2]);
        assert_eq!(starts(85), [0, 1, 2]);
        assert_eq!(starts(90), [0, 2]);
        assert_eq!(starts(95), [0]);
        assert_eq!(starts(720), [0]);
    }

    #[test]
    fn the_break_is_read_on_the_clock_across_days_and_months() {
        let shots = photos(&[
            Some("2024:02:28 23:30:00"),
            Some("2024:02:29 00:59:59"),
            Some("2024:03:01 00:00:00"),
            Some("2024:03:01 01:30:00"),
            Some("2026:12:31 23:00:00"),
            Some("2027:01:01 00:00:00"),
        ]);
        assert_eq!(ranges(&sessions(&shots, PAUSE)), [0..2, 2..4, 4..6]);
    }

    #[test]
    fn shots_without_a_time_are_the_last_session() {
        let shots = photos(&[Some("2026:10:25 08:00:00"), None, None]);
        let found = sessions(&shots, PAUSE);
        assert_eq!(ranges(&found), [0..1, 1..3]);
        assert!(found[0].dated);
        assert!(!found[1].dated);
        let undated = sessions(&photos(&[None, None]), PAUSE);
        assert_eq!((undated.len(), &undated[0].shots), (1, &(0..2)));
        assert!(sessions(&[], PAUSE).is_empty());
    }

    #[test]
    fn a_pair_is_one_shot_of_its_session() {
        let files = [
            file("P1.JPG", Kind::Photo, Some("2026:10:25 08:00:00")),
            file("P1.RW2", Kind::Raw, Some("2026:10:25 08:00:00")),
            file("P2.MP4", Kind::Video, Some("2026:10:25 08:05:00")),
        ];
        let shots = shots::shots(&files, true);
        let found = sessions(&shots, PAUSE);
        assert_eq!((found.len(), &found[0].shots), (1, &(0..2)));
    }

    /// 8:00, 9:00, 10:00 and 11:00 are one session; without the two in the
    /// middle the break would be three hours.
    #[test]
    fn a_shot_left_out_splits_no_session() {
        let shots = photos(&[
            Some("2026:10:24 08:00:00"),
            Some("2026:10:25 08:00:00"),
            Some("2026:10:25 09:00:00"),
            Some("2026:10:25 10:00:00"),
            Some("2026:10:25 11:00:00"),
            None,
        ]);
        let all = sessions(&shots, PAUSE);
        assert_eq!(ranges(&all), [0..1, 1..5, 5..6]);
        let left = of_kept(&all, &[1, 4, 5]);
        assert_eq!(ranges(&left), [0..2, 2..3]);
        assert_eq!([left[0].dated, left[1].dated], [true, false]);
        assert_eq!(of_kept(&all, &[0, 1, 2, 3, 4, 5]), all);
        assert!(of_kept(&all, &[]).is_empty());
    }

    #[test]
    fn a_session_is_cut_into_rows_of_the_columns() {
        let sessions = [
            Session {
                shots: 0..7,
                dated: true,
            },
            Session {
                shots: 7..9,
                dated: false,
            },
        ];
        let rows = rows(&sessions, 3);
        let found: Vec<(usize, Range<usize>)> =
            rows.iter().map(|r| (r.session, r.shots.clone())).collect();
        assert_eq!(found, [(0, 0..3), (0, 3..6), (0, 6..7), (1, 7..9)]);
    }

    #[test]
    fn a_shot_keeps_its_row_found_when_the_columns_change() {
        let sessions = [
            Session {
                shots: 0..7,
                dated: true,
            },
            Session {
                shots: 7..9,
                dated: true,
            },
        ];
        let three = rows(&sessions, 3);
        assert_eq!(row_of(&three, 0), Some(0));
        assert_eq!(row_of(&three, 6), Some(2));
        assert_eq!(row_of(&three, 7), Some(3));
        assert_eq!(row_of(&three, 9), None);
        let two = rows(&sessions, 2);
        assert_eq!(row_of(&two, 6), Some(3));
        assert_eq!(two[row_of(&two, 7).unwrap()].shots, 7..9);
    }

    #[test]
    fn the_keys_move_across_rows_and_sessions() {
        // Sessions of 7 and 2 shots in rows of 3: 0..3, 3..6, 6..7, 7..9.
        let sessions = [
            Session {
                shots: 0..7,
                dated: true,
            },
            Session {
                shots: 7..9,
                dated: true,
            },
        ];
        let rows = rows(&sessions, 3);
        let at = |shot, step| moved(&rows, shot, step);
        // Past the end of a row, of a session, and back.
        assert_eq!(at(2, Move::Forward), Some(3));
        assert_eq!(at(6, Move::Forward), Some(7));
        assert_eq!(at(7, Move::Back), Some(6));
        assert_eq!(at(0, Move::Back), Some(0));
        assert_eq!(at(8, Move::Forward), Some(8));
        // The same column; a shorter row takes its last shot.
        assert_eq!(at(4, Move::Down(1)), Some(6));
        assert_eq!(at(5, Move::Down(2)), Some(8));
        assert_eq!(at(8, Move::Up(1)), Some(6));
        assert_eq!(at(8, Move::Up(3)), Some(1));
        assert_eq!(at(1, Move::Up(1)), Some(1));
        // A page of more rows than there are stops at the ends.
        assert_eq!(at(1, Move::Down(10)), Some(8));
        assert_eq!(at(5, Move::First), Some(0));
        assert_eq!(at(5, Move::Last), Some(8));
        assert_eq!(moved(&[], 0, Move::Last), None);
    }

    #[test]
    fn the_columns_come_from_the_width() {
        // A tile of 100 px with margins of 6 px: three in 360 px.
        assert_eq!(columns(360, 112), 3);
        assert_eq!(columns(335, 112), 2);
        assert_eq!(columns(940, 112), MAX_COLUMNS);
        assert_eq!(columns(50, 112), 1);
        assert_eq!(columns(0, 0), 1);
    }

    #[test]
    fn three_thousand_shots_are_in_rows_within_5_ms() {
        let times: Vec<String> = (0..3000)
            .map(|i| {
                format!(
                    "2026:10:{:02} {:02}:{:02}:00",
                    1 + i / 600,
                    i / 60 % 10,
                    i % 60
                )
            })
            .collect();
        let shots = photos(&times.iter().map(|t| Some(t.as_str())).collect::<Vec<_>>());
        let started = Instant::now();
        let sessions = sessions(&shots, PAUSE);
        for columns in 1..=MAX_COLUMNS {
            let rows = rows(&sessions, columns);
            assert_eq!(rows.last().map(|r| r.shots.end), Some(3000));
        }
        let elapsed = started.elapsed();
        assert_eq!(sessions.len(), 5);
        assert!(elapsed.as_millis() < 5, "{elapsed:?}");
    }
}
