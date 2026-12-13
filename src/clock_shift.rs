// SPDX-License-Identifier: GPL-3.0-or-later

//! The clock of a camera corrected (PLAN.md 4.4, D79, D81): a shift for each
//! model, added to the time its photos and videos have. The folders, names and
//! sessions go by the corrected time; the file, its EXIF and the key of its
//! shot (D46) stay as they are.
//!
//! Not every video says which camera made it. In a source where all the
//! files that say it are from one camera such a video is taken for one of
//! that camera too.

use std::collections::{BTreeMap, BTreeSet};

use gtk::prelude::*;
use gtk::{gio, glib};

use crate::scan::{self, DateSource, Kind, MediaFile, Shift, Taken};

/// The key of the settings that has them.
const KEY: &str = "clock-shifts";

/// The most digits of the hours: a clock set back to the first day it knew
/// is years behind.
const HOUR_DIGITS: usize = 5;

/// The shift written as `+00:01:30`, in seconds: a sign, which may be left
/// out or be U+2212 MINUS SIGN, hours, minutes and seconds. Nothing is no
/// shift; `None` for anything else.
pub(crate) fn parse(text: &str) -> Option<i64> {
    let text = text.trim();
    if text.is_empty() {
        return Some(0);
    }
    let (sign, rest) = match text.strip_prefix(['-', '\u{2212}']) {
        Some(rest) => (-1, rest),
        None => (1, text.strip_prefix('+').unwrap_or(text)),
    };
    let parts: Vec<&str> = rest.split(':').collect();
    let &[hours, minutes, seconds] = parts.as_slice() else {
        return None;
    };
    let number = |part: &str, digits: std::ops::RangeInclusive<usize>| -> Option<i64> {
        let right = digits.contains(&part.len()) && part.bytes().all(|b| b.is_ascii_digit());
        right.then(|| part.parse().ok()).flatten()
    };
    let hours = number(hours, 1..=HOUR_DIGITS)?;
    let minutes = number(minutes, 2..=2).filter(|m| *m < 60)?;
    let seconds = number(seconds, 2..=2).filter(|s| *s < 60)?;
    Some(sign * (hours * 3_600 + minutes * 60 + seconds))
}

/// `seconds` as [`parse`] reads them: `+00:01:30`, `-01:00:00`.
pub(crate) fn text(seconds: i64) -> String {
    let sign = if seconds < 0 { '-' } else { '+' };
    let all = seconds.unsigned_abs();
    format!(
        "{sign}{:02}:{:02}:{:02}",
        all / 3_600,
        all / 60 % 60,
        all % 60
    )
}

/// The shift of each camera that has one, in seconds, by its model.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Shifts(BTreeMap<String, i64>);

impl Shifts {
    /// Those of the preferences.
    pub(crate) fn of_settings(settings: &gio::Settings) -> Self {
        let stored: BTreeMap<String, i64> = settings.get(KEY);
        Self::new(stored)
    }

    /// Saves them in the preferences.
    pub(crate) fn save(&self, settings: &gio::Settings) {
        if let Err(e) = settings.set(KEY, &self.0) {
            glib::g_warning!("harvest", "cannot save the shifts of the clocks: {e}");
        }
    }

    /// `camera` is shifted by `by` seconds from now on.
    pub(crate) fn set(&mut self, camera: &str, by: i64) {
        if by == 0 {
            self.0.remove(camera);
        } else {
            self.0.insert(camera.to_owned(), by);
        }
    }

    /// The cameras that have one.
    pub(crate) fn cameras(&self) -> impl Iterator<Item = &String> {
        self.0.keys()
    }

    /// Those of `shifts` that shift anything.
    pub(crate) fn new(shifts: impl IntoIterator<Item = (String, i64)>) -> Self {
        Self(shifts.into_iter().filter(|(_, by)| *by != 0).collect())
    }

    /// The shift of `camera`, 0 when it has none.
    pub(crate) fn of(&self, camera: &str) -> i64 {
        self.0.get(camera).copied().unwrap_or(0)
    }

    /// Corrects `taken`, the time of a file from `camera`, from what the
    /// camera wrote: whatever it was corrected by before does not count.
    /// The date of the file is not a time of the camera (D27).
    pub(crate) fn correct(&self, taken: &mut Taken, camera: Option<&str>) {
        if let Some(shift) = taken.shift.take() {
            taken.time = shift.camera_time;
        }
        let Some(camera) = camera.filter(|_| taken.source != DateSource::Modified) else {
            return;
        };
        let by = self.of(camera);
        if by == 0 {
            return;
        }
        // One out of the years a date can have stays as it was.
        let Some(corrected) = taken.time.shifted(by) else {
            return;
        };
        taken.shift = Some(Shift {
            by,
            camera: camera.to_owned(),
            camera_time: std::mem::replace(&mut taken.time, corrected),
        });
    }

    /// Corrects the times of `files`, all those of one source, and puts
    /// them in the order they were taken. A video that names no camera gets the
    /// shift of that of the others when there is one only.
    pub(crate) fn correct_source(&self, files: &mut [MediaFile]) {
        let cameras: BTreeSet<&str> = (files.iter())
            .filter_map(|file| file.camera.as_deref())
            .collect();
        let only = (cameras.len() == 1)
            .then(|| cameras.first().map(|camera| (*camera).to_owned()))
            .flatten();
        for file in &mut *files {
            let camera = match file.kind {
                Kind::Photo | Kind::Raw => file.camera.as_deref(),
                Kind::Video => file.camera.as_deref().or(only.as_deref()),
            };
            if let Some(taken) = &mut file.taken {
                self.correct(taken, camera);
            }
        }
        scan::in_order(files);
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::dates::LocalTime;
    use crate::on_disk::OnDisk;

    #[test]
    fn a_shift_is_read_as_it_is_written() {
        for (written, seconds) in [
            ("+00:01:30", 90),
            ("-01:00:00", -3_600),
            ("\u{2212}01:00:00", -3_600),
            ("00:00:05", 5),
            ("7:00:00", 25_200),
            (" +00:01:30 ", 90),
            ("", 0),
            ("+00:00:00", 0),
            ("-00:00:00", 0),
            ("+99999:59:59", 359_999_999),
        ] {
            assert_eq!(parse(written), Some(seconds), "{written:?}");
        }
        for wrong in [
            "1",
            "+",
            "01:30",
            "+00:01:3",
            "+00:1:30",
            "+00:60:00",
            "+00:00:60",
            "+100000:00:00",
            "++00:00:01",
            "+-00:00:01",
            "+00:00:01:00",
            "+00:00:-1",
            "00.01.30",
            "+٠٠:00:01",
        ] {
            assert_eq!(parse(wrong), None, "{wrong:?}");
        }
        for (seconds, written) in [
            (0, "+00:00:00"),
            (90, "+00:01:30"),
            (-90, "-00:01:30"),
            (359_999_999, "+99999:59:59"),
        ] {
            assert_eq!(text(seconds), written);
            assert_eq!(parse(written), Some(seconds));
        }
    }

    fn file(name: &str, kind: Kind, time: &str, camera: Option<&str>) -> MediaFile {
        let source = match kind {
            Kind::Video => DateSource::Video,
            _ => DateSource::Exif,
        };
        MediaFile {
            path: PathBuf::from(format!("/card/DCIM/{name}")),
            name: name.to_owned(),
            kind,
            size: 1,
            mtime_ns: 0,
            taken: Some(Taken::new(
                LocalTime::from_exif(&format!("2026:10:25 {time}"), None).unwrap(),
                source,
            )),
            camera: camera.map(ToOwned::to_owned),
            duration: None,
            key: Some(format!("key of {name}")),
            on_disk: OnDisk::New,
        }
    }

    /// `P1.JPG 08:01:30` of each file, in their order.
    fn times(files: &[MediaFile]) -> Vec<String> {
        files
            .iter()
            .map(|f| format!("{} {}", f.name, &f.taken.as_ref().unwrap().time.iso()[11..]))
            .collect()
    }

    fn lumix(by: i64) -> Shifts {
        Shifts::new([("DC-S5M2".to_owned(), by)])
    }

    #[test]
    fn the_photos_of_a_camera_go_to_their_place_among_those_of_another() {
        let mut files = [
            file("L1.JPG", Kind::Photo, "08:00:00", Some("DC-S5M2")),
            file("L1.RW2", Kind::Raw, "08:00:00", Some("DC-S5M2")),
            file("I1.JPG", Kind::Photo, "08:01:00", Some("iPhone 15")),
            file("L2.MP4", Kind::Video, "08:02:00", None),
            file("N1.JPG", Kind::Photo, "08:03:00", None),
        ];
        lumix(90).correct_source(&mut files);
        // Two cameras: the video may be of either.
        assert_eq!(
            times(&files),
            [
                "I1.JPG 08:01:00",
                "L1.JPG 08:01:30",
                "L1.RW2 08:01:30",
                "L2.MP4 08:02:00",
                "N1.JPG 08:03:00"
            ]
        );
        let shift = files[1].taken.as_ref().unwrap().shift.as_ref().unwrap();
        assert_eq!((shift.by, shift.camera.as_str()), (90, "DC-S5M2"));
        assert_eq!(files[1].key.as_deref(), Some("key of L1.JPG"));

        // Another shift counts from what the camera wrote, and none puts
        // it back.
        lumix(-60).correct_source(&mut files);
        assert_eq!(times(&files)[0], "L1.JPG 07:59:00");
        Shifts::default().correct_source(&mut files);
        assert_eq!(times(&files)[0], "L1.JPG 08:00:00");
        assert!(
            files
                .iter()
                .all(|f| f.taken.as_ref().unwrap().shift.is_none())
        );
    }

    #[test]
    fn the_videos_go_with_the_photos_of_the_only_camera() {
        let photo = |name, camera| file(name, Kind::Photo, "08:00:00", camera);
        let video = || file("V.MP4", Kind::Video, "08:00:10", None);
        let shifted = |mut files: Vec<MediaFile>| {
            lumix(90).correct_source(&mut files);
            let taken = files
                .iter()
                .find(|f| f.name == "V.MP4")
                .and_then(|f| f.taken.clone());
            let taken = taken.unwrap();
            (taken.time.iso(), taken.shift.map(|s| s.camera))
        };
        let moved = ("2026-10-25 08:01:40".to_owned(), Some("DC-S5M2".to_owned()));
        let stays = ("2026-10-25 08:00:10".to_owned(), None);
        assert_eq!(
            shifted(vec![photo("1.JPG", Some("DC-S5M2")), video()]),
            moved
        );
        // A photo that names no camera says nothing against it.
        assert_eq!(
            shifted(vec![
                photo("1.JPG", Some("DC-S5M2")),
                photo("2.JPG", None),
                video()
            ]),
            moved
        );
        assert_eq!(
            shifted(vec![
                photo("1.JPG", Some("DC-S5M2")),
                photo("2.JPG", Some("iPhone 15")),
                video()
            ]),
            stays
        );
        assert_eq!(shifted(vec![video()]), stays);
        // The camera of the others is not written down as its own.
        let mut files = [photo("1.JPG", Some("DC-S5M2")), video()];
        lumix(90).correct_source(&mut files);
        assert_eq!(files[1].camera, None);
    }

    #[test]
    fn a_video_that_names_its_camera_goes_by_its_clock() {
        let video = |name, camera| file(name, Kind::Video, "08:00:10", Some(camera));
        // Alone, and beside the photos and videos of another camera.
        let mut files = [video("V.MP4", "DC-S5M2")];
        lumix(90).correct_source(&mut files);
        assert_eq!(times(&files), ["V.MP4 08:01:40"]);
        let mut files = [
            file("I.JPG", Kind::Photo, "08:00:00", Some("iPhone 15")),
            video("I.MOV", "iPhone 15"),
            video("L.MP4", "DC-S5M2"),
            file("N.MP4", Kind::Video, "08:00:20", None),
        ];
        lumix(90).correct_source(&mut files);
        assert_eq!(
            times(&files),
            [
                "I.JPG 08:00:00",
                "I.MOV 08:00:10",
                "N.MP4 08:00:20",
                "L.MP4 08:01:40"
            ]
        );
        // One that names none goes with the only camera a video names.
        let mut files = [
            video("L.MP4", "DC-S5M2"),
            file("N.MP4", Kind::Video, "08:00:20", None),
        ];
        lumix(90).correct_source(&mut files);
        assert_eq!(times(&files), ["L.MP4 08:01:40", "N.MP4 08:01:50"]);
    }

    #[test]
    fn the_date_of_a_file_is_not_shifted() {
        let mut files = [
            file("1.JPG", Kind::Photo, "08:00:00", Some("DC-S5M2")),
            file("2.MP4", Kind::Video, "08:00:00", None),
        ];
        for file in &mut files {
            file.taken.as_mut().unwrap().source = DateSource::Modified;
        }
        lumix(90).correct_source(&mut files);
        assert_eq!(times(&files), ["1.JPG 08:00:00", "2.MP4 08:00:00"]);
    }

    #[test]
    fn a_shift_out_of_the_calendar_changes_nothing() {
        let mut files = [file("1.JPG", Kind::Photo, "08:00:00", Some("DC-S5M2"))];
        for by in [i64::MAX, i64::MIN, -70_000_000_000] {
            lumix(by).correct_source(&mut files);
            assert_eq!(times(&files), ["1.JPG 08:00:00"]);
            assert!(files[0].taken.as_ref().unwrap().shift.is_none());
        }
    }
}
