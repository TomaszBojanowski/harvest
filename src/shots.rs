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
pub(crate) struct Shot {
    /// The file the tile shows: the JPEG of a pair, otherwise the only one.
    pub(crate) main: MediaFile,
    /// The RAW file of a pair.
    pub(crate) raw: Option<MediaFile>,
    /// The RAW file of a pair is not imported (D65); one on its own is.
    pub(crate) leaves_raw: bool,
}

/// What the photos on disk say of a shot (D46).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Known {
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
    /// Its files that are imported.
    pub(crate) fn files(&self) -> impl Iterator<Item = &MediaFile> {
        let raw = self.raw.as_ref().filter(|_| !self.leaves_raw);
        std::iter::once(&self.main).chain(raw)
    }

    /// Its RAW file is not imported, and is not on disk either.
    pub(crate) fn loses_raw(&self) -> bool {
        self.leaves_raw
            && self
                .raw
                .as_ref()
                .is_some_and(|raw| !matches!(raw.on_disk, OnDisk::There(_)))
    }

    /// What the photos on disk say of it; a RAW file that is not imported
    /// is not missing (D65).
    pub(crate) fn known(&self) -> Known {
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
            (Some(_), Some(copy)) if self.leaves_raw => Known::Imported(copy),
            (Some(raw), Some(copy)) if there(raw).is_some() => Known::Imported(copy),
            (Some(_), Some(copy)) => Known::Missing { copy, raw: true },
            (Some(raw), None) => match there(raw) {
                Some(copy) => Known::Missing { copy, raw: false },
                None => gone(&self.main)
                    .or_else(|| gone(raw).filter(|_| !self.leaves_raw))
                    .map_or(Known::New, Known::Gone),
            },
            (None, None) => gone(&self.main).map_or(Known::New, Known::Gone),
        }
    }

    /// Imported already: each file of it has its copy on disk (D46). A pair
    /// with only its JPEG on disk is not.
    pub(crate) fn imported(&self) -> bool {
        matches!(self.known(), Known::Imported(_))
    }
}

/// Its folder and its name without the extension, in lower case.
fn pair_key(path: &Path) -> Option<(PathBuf, String)> {
    let stem = path.file_stem()?.to_str()?.to_lowercase();
    Some((path.parent()?.to_path_buf(), stem))
}

/// The name of a JPEG, which makes a pair with a RAW file.
pub(crate) fn is_jpeg_name(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("jpg") || e.eq_ignore_ascii_case("jpeg"))
}

fn is_jpeg(file: &MediaFile) -> bool {
    file.kind == Kind::Photo && is_jpeg_name(&file.path)
}

/// `files` as shots, in the order of `files`: a pair where its JPEG is.
/// Without `import_raw` the RAW files of the pairs are not imported (D65).
pub(crate) fn shots(files: &[MediaFile], import_raw: bool) -> Vec<Shot> {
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
        } else if file.kind == Kind::Raw
            && key.as_ref().is_some_and(|k| {
                jpegs.contains(k) && raws.get(k).is_some_and(|r| r.path == file.path)
            })
        {
            // Shown with its JPEG; another RAW of the same name is a shot of
            // its own.
            continue;
        } else {
            None
        };
        shots.push(Shot {
            main: file.clone(),
            leaves_raw: raw.is_some() && !import_raw,
            raw,
        });
    }
    shots
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::selection::Selection;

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
        let imported: Vec<bool> = shots(&files, true).iter().map(Shot::imported).collect();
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
        let known: Vec<Known> = shots(&files, true).iter().map(Shot::known).collect();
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

    /// Without its RAW file a pair is imported once its JPEG is, and new,
    /// gone or with its JPEG missing as the JPEG is (D65); with it the same
    /// files are as ever.
    #[test]
    fn a_pair_that_leaves_its_raw_is_known_by_its_jpeg() {
        let on_disk = |path: &str, kind, on_disk| MediaFile {
            on_disk,
            ..file(path, kind)
        };
        let there = |name: &str| OnDisk::There(format!("/h/{name}").into());
        let gone = |name: &str| OnDisk::Gone(format!("/h/{name}").into());
        let files = [
            on_disk("/c/P1.JPG", Kind::Photo, there("a.JPG")),
            on_disk("/c/P1.RW2", Kind::Raw, OnDisk::New),
            on_disk("/c/P2.JPG", Kind::Photo, OnDisk::New),
            on_disk("/c/P2.RW2", Kind::Raw, gone("b.RW2")),
            on_disk("/c/P3.JPG", Kind::Photo, gone("c.JPG")),
            on_disk("/c/P3.RW2", Kind::Raw, OnDisk::New),
            on_disk("/c/P4.JPG", Kind::Photo, OnDisk::New),
            on_disk("/c/P4.RW2", Kind::Raw, there("d.RW2")),
            on_disk("/c/P5.RW2", Kind::Raw, OnDisk::New),
        ];
        let path = |name: &str| PathBuf::from(format!("/h/{name}"));
        let jpeg_missing = Known::Missing {
            copy: path("d.RW2"),
            raw: false,
        };
        let with: Vec<Known> = shots(&files, true).iter().map(Shot::known).collect();
        assert_eq!(
            with,
            [
                Known::Missing {
                    copy: path("a.JPG"),
                    raw: true
                },
                Known::Gone(path("b.RW2")),
                Known::Gone(path("c.JPG")),
                jpeg_missing.clone(),
                Known::New,
            ]
        );
        let without = shots(&files, false);
        let known: Vec<Known> = without.iter().map(Shot::known).collect();
        assert_eq!(
            known,
            [
                Known::Imported(path("a.JPG")),
                Known::New,
                Known::Gone(path("c.JPG")),
                jpeg_missing,
                Known::New,
            ]
        );
        // Said of a RAW file that is nowhere but on the card.
        let loses: Vec<bool> = without.iter().map(Shot::loses_raw).collect();
        assert_eq!(loses, [true, true, true, false, false]);
        assert!(!shots(&files, true).iter().any(Shot::loses_raw));
    }

    /// Both ways of the switch, the shots are selected as at first while
    /// the user changed nothing, and otherwise stay as they were (D46).
    #[test]
    fn the_switch_of_raw_selects_as_at_first_until_the_user_changes_something() {
        let files = [
            MediaFile {
                on_disk: OnDisk::There("/h/a.JPG".into()),
                ..file("/c/P1.JPG", Kind::Photo)
            },
            file("/c/P1.RW2", Kind::Raw),
            file("/c/P2.JPG", Kind::Photo),
        ];
        let at_first = |shots: &[Shot]| -> Vec<(PathBuf, bool)> {
            let state = |s: &Shot| (s.main.path.clone(), !s.imported());
            shots.iter().map(state).collect()
        };
        let again = |import_raw: bool, old: &Selection| -> Selection {
            let states = at_first(&shots(&files, import_raw));
            Selection::again(
                states.iter().map(|(path, s)| (path.as_path(), *s)),
                states.iter().map(|(path, _)| path.as_path()),
                old,
            )
        };
        let selected = |s: &Selection| [s.is_selected(0), s.is_selected(1)];
        let with = again(true, &Selection::all(2));
        assert_eq!(selected(&with), [true, true]);
        let without = again(false, &with);
        assert_eq!(selected(&without), [false, true]);
        assert_eq!(selected(&again(true, &without)), [true, true]);
        // Changed by the user on either side, it stays.
        let mut changed = again(true, &without);
        changed.toggle(1);
        let kept = again(false, &changed);
        assert_eq!(selected(&kept), [true, false]);
        assert_eq!(selected(&again(true, &kept)), [true, false]);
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
            names(&shots(&files, true)),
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
            names(&shots(&files, true)),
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
        assert!(shots(&files, true).iter().all(|s| s.raw.is_none()));
        assert_eq!(shots(&files, true).len(), 4);
    }

    #[test]
    fn a_second_raw_of_the_same_name_is_a_shot_of_its_own() {
        let files = [
            file("/c/P1.JPG", Kind::Photo),
            file("/c/P1.RW2", Kind::Raw),
            file("/c/P1.DNG", Kind::Raw),
        ];
        let all: usize = shots(&files, true).iter().map(|s| s.files().count()).sum();
        assert_eq!(all, 3, "{:?}", names(&shots(&files, true)));
    }
}
