// SPDX-License-Identifier: GPL-3.0-or-later

//! Shots: what the grid shows as one tile. A JPEG and a RAW file of the
//! same name in the same folder are one shot, as the camera took them
//! together; import and renaming take them together too (PLAN.md 4.2,
//! D14).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::on_disk::OnDisk;
use crate::scan::{Kind, MediaFile};

#[derive(Clone, Debug)]
pub struct Shot {
    /// The file the tile shows: the JPEG of a pair, otherwise the only one.
    pub main: MediaFile,
    /// The RAW file of a pair.
    pub raw: Option<MediaFile>,
}

/// What the photos on disk say of a shot (D46).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Known {
    /// None of its files is there.
    New,
    /// Each of its files has its copy: the copy of the file the tile shows.
    Imported(PathBuf),
    /// It was imported, but no copy of it is in place: where one was.
    Gone(PathBuf),
    /// A pair with one file on disk, at `copy`; `raw` when the RAW file is
    /// the one missing.
    Missing { copy: PathBuf, raw: bool },
}

impl Shot {
    /// What the photos on disk say of it.
    pub fn known(&self) -> Known {
        let there = |file: &MediaFile| match &file.on_disk {
            OnDisk::There(copy) => Some(copy.clone()),
            _ => None,
        };
        let gone = |file: &MediaFile| match &file.on_disk {
            OnDisk::Gone(copy) => Some(copy.clone()),
            _ => None,
        };
        match (&self.raw, there(&self.main)) {
            (None, Some(copy)) => Known::Imported(copy),
            (Some(raw), Some(copy)) if there(raw).is_some() => Known::Imported(copy),
            (Some(_), Some(copy)) => Known::Missing { copy, raw: true },
            (Some(raw), None) => match there(raw) {
                Some(copy) => Known::Missing { copy, raw: false },
                None => gone(&self.main)
                    .or_else(|| gone(raw))
                    .map_or(Known::New, Known::Gone),
            },
            (None, None) => gone(&self.main).map_or(Known::New, Known::Gone),
        }
    }

    /// Imported already: each file of it has its copy on disk (D46). A pair
    /// with only its JPEG on disk is not.
    pub fn imported(&self) -> bool {
        matches!(self.known(), Known::Imported(_))
    }
}

/// Its folder and its name without the extension, in lower case.
fn pair_key(path: &Path) -> Option<(PathBuf, String)> {
    let stem = path.file_stem()?.to_str()?.to_lowercase();
    Some((path.parent()?.to_path_buf(), stem))
}

fn is_jpeg(file: &MediaFile) -> bool {
    file.kind == Kind::Photo
        && file
            .path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("jpg") || e.eq_ignore_ascii_case("jpeg"))
}

/// `files` as shots, in the order of `files`: a pair where its JPEG is.
pub fn shots(files: &[MediaFile]) -> Vec<Shot> {
    let mut raws: HashMap<(PathBuf, String), &MediaFile> = HashMap::new();
    let mut jpegs = HashSet::new();
    for file in files {
        let Some(key) = pair_key(&file.path) else {
            continue;
        };
        if file.kind == Kind::Raw {
            raws.entry(key).or_insert(file);
        } else if is_jpeg(file) {
            jpegs.insert(key);
        }
    }

    let mut paired = HashSet::new();
    let mut shots = Vec::with_capacity(files.len());
    for file in files {
        let key = pair_key(&file.path);
        let raw = if is_jpeg(file) {
            key.as_ref()
                .and_then(|k| raws.get(k))
                .filter(|_| paired.insert(key.clone()))
                .map(|raw| (*raw).clone())
        } else if file.kind == Kind::Raw && key.as_ref().is_some_and(|k| jpegs.contains(k)) {
            // Shown with its JPEG.
            continue;
        } else {
            None
        };
        shots.push(Shot {
            main: file.clone(),
            raw,
        });
    }
    shots
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(path: &str, kind: Kind) -> MediaFile {
        MediaFile {
            path: PathBuf::from(path),
            name: path.to_owned(),
            kind,
            size: 0,
            mtime_ns: 0,
            taken: None,
            camera: None,
            duration: None,
            key: None,
            on_disk: OnDisk::New,
        }
    }

    fn names(shots: &[Shot]) -> Vec<(String, Option<String>)> {
        shots
            .iter()
            .map(|s| (s.main.name.clone(), s.raw.as_ref().map(|r| r.name.clone())))
            .collect()
    }

    #[test]
    fn a_shot_is_imported_when_each_of_its_files_is_on_disk() {
        let on_disk = |path: &str, kind, on_disk| MediaFile {
            on_disk,
            ..file(path, kind)
        };
        let there = || OnDisk::There("/h/Obrazy/a".into());
        let gone = || OnDisk::Gone("/h/Obrazy/a".into());
        let files = [
            on_disk("/c/P1.JPG", Kind::Photo, there()),
            on_disk("/c/P1.RW2", Kind::Raw, there()),
            on_disk("/c/P2.JPG", Kind::Photo, there()),
            on_disk("/c/P2.RW2", Kind::Raw, OnDisk::New),
            on_disk("/c/P3.JPG", Kind::Photo, there()),
            on_disk("/c/P4.MP4", Kind::Video, gone()),
            on_disk("/c/P5.MP4", Kind::Video, OnDisk::New),
        ];
        let imported: Vec<bool> = shots(&files).iter().map(Shot::imported).collect();
        // A pair with only its JPEG on disk is not.
        assert_eq!(imported, [true, false, true, false, false]);
    }

    #[test]
    fn a_shot_is_new_imported_gone_or_missing_a_file_of_its_pair() {
        let on_disk = |path: &str, kind, on_disk| MediaFile {
            on_disk,
            ..file(path, kind)
        };
        let there = |name: &str| OnDisk::There(format!("/h/Obrazy/{name}").into());
        let gone = |name: &str| OnDisk::Gone(format!("/h/Obrazy/{name}").into());
        let files = [
            on_disk("/c/P1.JPG", Kind::Photo, there("a.JPG")),
            on_disk("/c/P1.RW2", Kind::Raw, there("a.RW2")),
            on_disk("/c/P2.JPG", Kind::Photo, there("b.JPG")),
            on_disk("/c/P2.RW2", Kind::Raw, gone("b.RW2")),
            on_disk("/c/P3.JPG", Kind::Photo, OnDisk::New),
            on_disk("/c/P3.RW2", Kind::Raw, there("c.RW2")),
            on_disk("/c/P4.JPG", Kind::Photo, gone("d.JPG")),
            on_disk("/c/P4.RW2", Kind::Raw, OnDisk::New),
            on_disk("/c/P7.JPG", Kind::Photo, OnDisk::New),
            on_disk("/c/P7.RW2", Kind::Raw, gone("f.RW2")),
            on_disk("/c/P5.MP4", Kind::Video, gone("e.MP4")),
            on_disk("/c/P6.MP4", Kind::Video, OnDisk::New),
        ];
        let known: Vec<Known> = shots(&files).iter().map(Shot::known).collect();
        let path = |name: &str| PathBuf::from(format!("/h/Obrazy/{name}"));
        assert_eq!(
            known,
            [
                Known::Imported(path("a.JPG")),
                Known::Missing {
                    copy: path("b.JPG"),
                    raw: true
                },
                Known::Missing {
                    copy: path("c.RW2"),
                    raw: false
                },
                Known::Gone(path("d.JPG")),
                Known::Gone(path("f.RW2")),
                Known::Gone(path("e.MP4")),
                Known::New,
            ]
        );
    }

    #[test]
    fn a_jpeg_and_its_raw_are_one_shot() {
        let files = [
            file("/c/103_PANA/P1034577.JPG", Kind::Photo),
            file("/c/103_PANA/P1034577.RW2", Kind::Raw),
            file("/c/103_PANA/P1034578.JPG", Kind::Photo),
            file("/c/103_PANA/P1034579.RW2", Kind::Raw),
            file("/c/103_PANA/P1034580.MP4", Kind::Video),
        ];
        assert_eq!(
            names(&shots(&files)),
            [
                (
                    "/c/103_PANA/P1034577.JPG".into(),
                    Some("/c/103_PANA/P1034577.RW2".into())
                ),
                ("/c/103_PANA/P1034578.JPG".into(), None),
                ("/c/103_PANA/P1034579.RW2".into(), None),
                ("/c/103_PANA/P1034580.MP4".into(), None),
            ]
        );
    }

    #[test]
    fn a_raw_before_its_jpeg_still_goes_with_it() {
        // The RAW has no EXIF time and came first.
        let files = [
            file("/c/a/IMG_1.cr3", Kind::Raw),
            file("/c/a/IMG_1.jpg", Kind::Photo),
        ];
        assert_eq!(
            names(&shots(&files)),
            [("/c/a/IMG_1.jpg".into(), Some("/c/a/IMG_1.cr3".into()))]
        );
    }

    #[test]
    fn only_the_same_folder_pairs() {
        let files = [
            file("/c/100/P1.JPG", Kind::Photo),
            file("/c/101/P1.RW2", Kind::Raw),
            file("/c/100/P2.PNG", Kind::Photo),
            file("/c/100/P2.RW2", Kind::Raw),
        ];
        assert!(shots(&files).iter().all(|s| s.raw.is_none()));
        assert_eq!(shots(&files).len(), 4);
    }
}
