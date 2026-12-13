// SPDX-License-Identifier: GPL-3.0-or-later

//! The clock of a camera corrected (PLAN.md 4.4, D79): a shift for each
//! model of EXIF, added to the time its photos have. The folders, names and
//! sessions go by the corrected time; the file, its EXIF and the key of its
//! shot (D46) stay as they are.
//!
//! A video does not say which camera made it. In a source whose photos are
//! all from one camera its videos are taken for those of that camera too:
//! its one clock is wrong in both.

use std::collections::{BTreeMap, BTreeSet};

use gtk::gio;
use gtk::prelude::*;

use crate::scan::{self, DateSource, Kind, MediaFile, Shift, Taken};

/// The key of the settings that has them.
const KEY: &str = "clock-shifts";

/// The shift of each camera that has one, in seconds, by its model.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Shifts(BTreeMap<String, i64>);

impl Shifts {
    /// Those of the preferences.
    pub(crate) fn of_settings(settings: &gio::Settings) -> Self {
        let stored: BTreeMap<String, i64> = settings.get(KEY);
        Self::new(stored)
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
    fn correct(&self, taken: &mut Taken, camera: Option<&str>) {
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
            camera_time: std::mem::replace(&mut taken.time, corrected),
        });
    }

    /// Corrects the times of `files`, all those of one source, and puts
    /// them in the order they were taken. The videos get the shift of the
    /// camera of the photos when there is one only.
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
                Kind::Video => only.as_deref(),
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
        assert_eq!(shift.by, 90);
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
            (taken.time.iso(), taken.shift.map(|s| s.by))
        };
        let moved = ("2026-10-25 08:01:40".to_owned(), Some(90));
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
        // The video keeps no camera of its own (D79).
        let mut files = [photo("1.JPG", Some("DC-S5M2")), video()];
        lumix(90).correct_source(&mut files);
        assert_eq!(files[1].camera, None);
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
