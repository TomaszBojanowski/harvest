// SPDX-License-Identifier: GPL-3.0-or-later

//! The files of a folder as renaming sees them (PLAN.md 4.11): every name in
//! each of its folders, the photos and videos with their dates, and what
//! the log of imports knows of them. Nothing is written; folders and files
//! are read without changing their times of access.

use std::collections::{BTreeMap, HashSet};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::SystemTime;

use gtk::glib;

use super::plan::{self, COMMENTS, Files, Found, Media, is_comments};
use super::{CannotOpen, Place};
use crate::db::Database;
use crate::scan::{self, Head};
use crate::source_file;

/// What is looked at.
#[derive(Clone, Debug)]
pub(crate) struct Asked {
    pub(crate) root: PathBuf,
    /// The folders in it too.
    pub(crate) deep: bool,
    /// Only these files, when they were dropped or opened from Files; the
    /// others of their folders are found all the same.
    pub(crate) only: Option<HashSet<PathBuf>>,
}

impl Asked {
    /// One of the files asked for alone is in `folder` of the root.
    fn has_file_in(&self, folder: &Path) -> bool {
        let folder = self.root.join(folder);
        (self.only.iter().flatten()).any(|file| file.starts_with(&folder))
    }
}

/// What was found.
#[derive(Debug, Default)]
pub(crate) struct Looked {
    /// The root without links.
    pub(crate) root: PathBuf,
    pub(crate) files: Files,
    /// The photos and videos to be shown, by their places in the files.
    pub(crate) shown: Vec<usize>,
}

impl Looked {
    /// The whole path of a file of [`Looked::files`].
    pub(crate) fn path(&self, file: usize) -> PathBuf {
        let found = &self.files.files[file];
        self.root.join(&found.folder).join(&found.name)
    }

    /// Shows and selects only the kits that have one of the files `only`,
    /// which are named under `root`, with the links that may be in it.
    fn show_only(&mut self, only: &HashSet<PathBuf>, root: &Path) {
        self.shown.clear();
        for kit in plan::kits(&self.files.files) {
            let asked = kit.iter().any(|i| {
                let found = &self.files.files[*i];
                only.contains(&root.join(&found.folder).join(&found.name))
            });
            for i in kit {
                if let Some(media) = self.files.files[i].media.as_mut() {
                    media.selected = asked;
                    if asked {
                        self.shown.push(i);
                    }
                }
            }
        }
    }
}

/// Looks through the folder of `asked`, with the log of imports of
/// `database` for the names of the files on their cards and their
/// sessions. `progress` hears of the photos and videos read so far, of all.
pub(crate) fn look(
    asked: &Asked,
    database: Option<&Path>,
    stop: &AtomicBool,
    mut progress: impl FnMut(usize, usize),
) -> Result<Looked, CannotOpen> {
    let place = Place::open(&asked.root)?;
    let mut looked = Looked {
        root: place.path.clone(),
        ..Looked::default()
    };
    looked.files.place = (place.path.file_name())
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut folders = vec![(PathBuf::new(), 0)];
    while let Some((relative, depth)) = folders.pop() {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        let path = looked.root.join(&relative);
        let listed = place.folder(&relative).and_then(|folder| {
            let entries = source_file::read_dir(&folder.path(""))?;
            Ok((folder, entries))
        });
        let (folder, entries) = match listed {
            Ok(listed) => listed,
            Err(e) => {
                glib::g_warning!("harvest", "cannot read {}: {e}", path.display());
                continue;
            }
        };
        let mut names = Vec::new();
        // Of the hidden folders only that of the comments of gThumb,
        // which is read with its folder, and nothing in it.
        let comments = is_comments(&relative);
        for entry in entries {
            let entry = match entry {
                Ok(entry) => entry,
                Err(e) => {
                    glib::g_warning!("harvest", "cannot read {}: {e}", path.display());
                    break;
                }
            };
            // A name that is no text stays as it is, among the files that stay.
            let Some(name) = entry.name.to_str().map(str::to_owned) else {
                let name = String::from_utf8_lossy(entry.name.as_bytes()).into_owned();
                looked
                    .files
                    .others
                    .entry(relative.clone())
                    .or_default()
                    .push(name);
                continue;
            };
            let stat = folder.stat(&name).ok().flatten();
            let is_file = stat.is_some_and(|stat| stat.is_file);
            if entry.is_dir && !comments && (!name.starts_with('.') || name == COMMENTS) {
                let same = stat.is_some_and(|stat| stat.device == place.device);
                let inner = relative.join(&name);
                let wanted = asked.deep || asked.has_file_in(&inner);
                if same && (name == COMMENTS || wanted && depth < scan::MAX_DEPTH) {
                    folders.push((inner, depth + 1));
                }
            }
            names.push(name.clone());
            let wanted = !name.starts_with('.') && (!comments || name.ends_with(".xml"));
            match stat.filter(|_| is_file && wanted) {
                Some(stat) => {
                    looked.files.files.push(Found {
                        folder: relative.clone(),
                        media: (scan::kind_of(Path::new(&name))).filter(|_| !comments).map(
                            |kind| Media {
                                kind,
                                taken: None,
                                camera: String::new(),
                                session: String::new(),
                                exif: BTreeMap::new(),
                                original: None,
                                selected: true,
                            },
                        ),
                        name,
                        size: stat.size,
                        mtime_ns: stat.mtime_ns,
                        inode: stat.inode,
                    });
                }
                None => {
                    looked
                        .files
                        .others
                        .entry(relative.clone())
                        .or_default()
                        .push(name);
                }
            }
        }
        if folder.ignores_case(&names).unwrap_or(false) {
            looked.files.ignore_case.insert(relative);
        }
    }

    let media: Vec<usize> = (0..looked.files.files.len())
        .filter(|i| looked.files.files[*i].media.is_some())
        .collect();
    let zone = glib::TimeZone::local();
    let imported = database
        .map(|path| Database::open(path).and_then(|database| database.imported_files()))
        .transpose()
        .inspect_err(|e| glib::g_warning!("harvest", "cannot read the log of imports: {e}"))
        .ok()
        .flatten()
        .unwrap_or_default();
    let total = media.len();
    for (done, i) in media.iter().enumerate() {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        let path = looked.path(*i);
        let found = &mut looked.files.files[*i];
        let media = found.media.as_mut().expect("only photos and videos");
        let head = Head::read(&path, media.kind);
        let modified = SystemTime::UNIX_EPOCH.checked_add(std::time::Duration::from_nanos(
            found.mtime_ns.max(0).cast_unsigned(),
        ));
        let of_scan = scan::Found {
            path: path.clone(),
            kind: media.kind,
            size: found.size,
            modified,
        };
        media.taken = scan::time_of(&of_scan, head.exif, head.movie.as_ref(), &zone);
        media.camera = head.camera.unwrap_or_default();
        if let Some((original, session)) = imported.get(&path) {
            media.original = Some(original.clone());
            media.session = session.clone().unwrap_or_default();
        }
        looked.shown.push(*i);
        progress(done + 1, total);
    }
    if let Some(only) = &asked.only {
        looked.show_only(only, &asked.root);
    }
    Ok(looked)
}

/// The fields of EXIF that `keys` name, read from the photos of `looked`
/// that do not have them yet. A video has none.
pub(crate) fn read_exif(looked: &mut Looked, keys: &[String]) {
    let keys: Vec<&str> = keys.iter().map(String::as_str).collect();
    for i in 0..looked.files.files.len() {
        let path = looked.path(i);
        let Some(media) =
            (looked.files.files[i].media.as_mut()).filter(|media| media.kind != scan::Kind::Video)
        else {
            continue;
        };
        let missing: Vec<&str> = (keys.iter().copied())
            .filter(|key| !media.exif.contains_key(*key))
            .collect();
        if missing.is_empty() {
            continue;
        }
        let values = crate::metadata::exif_values(&path, &missing);
        for key in missing {
            // Not there: empty, so that it is not read again.
            let value = values.get(key).cloned().unwrap_or_default();
            media.exif.insert(key.to_owned(), value);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::pattern::split;
    use crate::testutil::TestDir;

    fn names(looked: &Looked) -> Vec<String> {
        let mut names: Vec<String> = (looked.files.files.iter())
            .map(|f| f.folder.join(&f.name).to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    fn look_at(dir: &TestDir, deep: bool, only: Option<HashSet<PathBuf>>) -> Looked {
        let asked = Asked {
            root: dir.path().join("photos"),
            deep,
            only,
        };
        look(&asked, None, &AtomicBool::new(false), |_, _| {}).unwrap()
    }

    #[test]
    fn every_name_of_a_folder_is_found_and_nothing_is_written() {
        let dir = TestDir::new();
        dir.write("photos/P1.JPG", b"photo");
        dir.write("photos/P1.xmp", b"sidecar");
        dir.write("photos/.hidden.JPG", b"hidden");
        dir.write("photos/sub/P2.JPG", b"photo");
        std::os::unix::fs::symlink("P1.JPG", dir.path().join("photos/link.JPG")).unwrap();
        let before = fs::metadata(dir.path().join("photos"))
            .unwrap()
            .modified()
            .unwrap();
        let looked = look_at(&dir, false, None);
        assert_eq!(names(&looked), ["P1.JPG", "P1.xmp"]);
        let others = &looked.files.others[Path::new("")];
        let mut others = others.clone();
        others.sort();
        // Hidden, a folder and a link are names that are taken.
        assert_eq!(others, [".hidden.JPG", "link.JPG", "sub"]);
        assert!(looked.files.files[1].media.is_none() || looked.files.files[0].media.is_none());
        assert_eq!(looked.shown.len(), 1);
        // With its folders.
        let looked = look_at(&dir, true, None);
        assert_eq!(names(&looked), ["P1.JPG", "P1.xmp", "sub/P2.JPG"]);
        assert_eq!(looked.shown.len(), 2);
        assert_eq!(looked.files.place, "photos");
        assert!(looked.files.ignore_case.is_empty());
        let after = fs::metadata(dir.path().join("photos"))
            .unwrap()
            .modified()
            .unwrap();
        assert_eq!(before, after);
        // The date is that of the file where there is none of its own.
        let media = looked
            .files
            .files
            .iter()
            .find_map(|f| f.media.as_ref())
            .unwrap();
        assert_eq!(
            media.taken.as_ref().map(|t| t.source),
            Some(scan::DateSource::Modified)
        );
    }

    #[test]
    fn a_name_not_in_utf8_is_left_as_it_is_among_the_files_that_stay() {
        use std::os::unix::ffi::OsStrExt;
        let dir = TestDir::new();
        dir.write("photos/P1.JPG", b"photo");
        // „łód” in ISO-8859-2.
        let odd = dir
            .path()
            .join("photos")
            .join(std::ffi::OsStr::from_bytes(b"\xb3\xf3d.JPG"));
        fs::write(&odd, b"photo").unwrap();
        let looked = look_at(&dir, false, None);
        assert_eq!(names(&looked), ["P1.JPG"]);
        assert_eq!(
            looked.files.others[Path::new("")],
            ["\u{fffd}\u{fffd}d.JPG"]
        );
    }

    #[test]
    fn files_opened_alone_are_those_shown_and_selected() {
        let dir = TestDir::new();
        dir.write("photos/P1.JPG", b"photo");
        dir.write("photos/P2.JPG", b"photo");
        let only = HashSet::from([dir.path().join("photos/P2.JPG")]);
        let looked = look_at(&dir, false, Some(only));
        let shown: Vec<&str> = (looked.shown.iter())
            .map(|i| looked.files.files[*i].name.as_str())
            .collect();
        assert_eq!(shown, ["P2.JPG"]);
        let selected = |name: &str| {
            let file = looked.files.files.iter().find(|f| f.name == name).unwrap();
            file.media.as_ref().unwrap().selected
        };
        assert!(selected("P2.JPG") && !selected("P1.JPG"));
    }

    /// The folder is shown without the links that lead to it.
    #[test]
    fn files_opened_through_a_link_are_shown() {
        let dir = TestDir::new();
        dir.write("disk/photos/P1.JPG", b"photo");
        dir.write("disk/photos/P2.JPG", b"photo");
        std::os::unix::fs::symlink("disk", dir.path().join("link")).unwrap();
        let root = dir.path().join("link/photos");
        let asked = Asked {
            only: Some(HashSet::from([root.join("P2.JPG")])),
            root,
            deep: false,
        };
        let looked = look(&asked, None, &AtomicBool::new(false), |_, _| {}).unwrap();
        let shown: Vec<&str> = (looked.shown.iter())
            .map(|i| looked.files.files[*i].name.as_str())
            .collect();
        assert_eq!(shown, ["P2.JPG"]);
    }

    /// A rename moved it there. The other folders may hold the whole library.
    #[test]
    fn of_the_folders_only_that_of_a_file_opened_is_read() {
        let dir = TestDir::new();
        dir.write("photos/2026/P1.JPG", b"photo");
        dir.write("photos/2025/P2.JPG", b"photo");
        let root = dir.path().join("photos");
        let asked = Asked {
            only: Some(HashSet::from([root.join("2026/P1.JPG")])),
            root,
            deep: false,
        };
        let looked = look(&asked, None, &AtomicBool::new(false), |_, _| {}).unwrap();
        let read: Vec<&str> = (looked.files.files.iter())
            .map(|found| found.name.as_str())
            .collect();
        assert_eq!(read, ["P1.JPG"]);
        assert_eq!(looked.shown, [0]);
    }

    /// A RAW file, the film of a Live Photo or a sidecar opened alone stands
    /// for its photo: they are renamed together.
    #[test]
    fn a_file_opened_without_its_photo_shows_the_photo() {
        let dir = TestDir::new();
        for name in ["P1.JPG", "P1.RW2", "P2.JPG", "P2.RW2", "P2.xmp"] {
            dir.write(&format!("photos/{name}"), b"photo");
        }
        dir.write("photos/P3.JPG", b"photo");
        for name in ["P1.RW2", "P2.xmp"] {
            let only = HashSet::from([dir.path().join("photos").join(name)]);
            let looked = look_at(&dir, false, Some(only));
            let shown = (looked.shown.iter()).map(|i| looked.files.files[*i].name.as_str());
            let kit = [".JPG", ".RW2"].map(|ext| format!("{}{ext}", split(name).0));
            let kit = kit.iter().map(String::as_str).collect();
            assert_eq!(shown.collect::<HashSet<_>>(), kit, "{name}");
            let selected: HashSet<&str> = (looked.files.files.iter())
                .filter(|f| f.media.as_ref().is_some_and(|media| media.selected))
                .map(|f| split(&f.name).0)
                .collect();
            assert_eq!(selected, HashSet::from([split(name).0]));
        }
    }

    #[test]
    fn a_folder_outside_of_the_places_of_the_tests_is_not_looked_at() {
        let asked = Asked {
            root: PathBuf::from("/usr/share"),
            deep: false,
            only: None,
        };
        assert!(look(&asked, None, &AtomicBool::new(false), |_, _| {}).is_err());
    }

    /// The fields of EXIF are read once, and an empty one stays empty.
    #[test]
    fn fields_of_exif_are_read_once() {
        if let Err(e) = crate::metadata::init() {
            crate::test_env::skip("fields_of_exif_are_read_once", &e.to_string());
            return;
        }
        let dir = TestDir::new();
        let card = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/karta/DCIM/100TEST");
        fs::create_dir_all(dir.path().join("photos")).unwrap();
        fs::copy(card.join("P1000001.JPG"), dir.path().join("photos/P1.JPG")).unwrap();
        let mut looked = look_at(&dir, false, None);
        let keys = ["Model".to_owned(), "LensModel".to_owned()];
        read_exif(&mut looked, &keys);
        let media = looked.files.files[0].media.as_ref().unwrap();
        assert_eq!(media.camera, "DC-S5M2");
        assert_eq!(media.exif.get("Model").map(String::as_str), Some("DC-S5M2"));
        assert_eq!(media.exif.get("LensModel").map(String::as_str), Some(""));
    }

    /// A video has no EXIF: it is not read for it, to no purpose and whole.
    #[test]
    fn a_video_is_not_read_for_fields_of_exif() {
        if let Err(e) = crate::metadata::init() {
            crate::test_env::skip("a_video_is_not_read_for_fields_of_exif", &e.to_string());
            return;
        }
        let dir = TestDir::new();
        let card = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/karta/DCIM/100TEST");
        fs::create_dir_all(dir.path().join("photos")).unwrap();
        // The bytes of a photo show whether the file was read.
        fs::copy(card.join("P1000001.JPG"), dir.path().join("photos/P1.MP4")).unwrap();
        let mut looked = look_at(&dir, false, None);
        read_exif(&mut looked, &["Model".to_owned()]);
        let media = looked.files.files[0].media.as_ref().unwrap();
        assert!(media.exif.is_empty());
    }

    /// The video names the camera as a photo does (D81).
    #[test]
    fn a_video_has_the_camera_it_names() {
        let dir = TestDir::new();
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
        fs::create_dir_all(dir.path().join("photos")).unwrap();
        for (from, to) in [
            ("film/P1000005.MP4", "named.MP4"),
            ("karta/DCIM/100TEST/P1000003.MP4", "unnamed.MP4"),
        ] {
            fs::copy(fixtures.join(from), dir.path().join("photos").join(to)).unwrap();
        }
        let looked = look_at(&dir, false, None);
        let cameras: BTreeMap<&str, &str> = (looked.files.files.iter())
            .map(|file| {
                (
                    file.name.as_str(),
                    file.media.as_ref().unwrap().camera.as_str(),
                )
            })
            .collect();
        let expected = BTreeMap::from([("named.MP4", "DC-S5M2"), ("unnamed.MP4", "")]);
        assert_eq!(cameras, expected);
    }

    /// The name on the card and the session come from the log of imports.
    #[test]
    fn a_copy_of_an_import_has_its_name_on_the_card() {
        use crate::db::{NewFile, NewImport, Verified};
        let dir = TestDir::new();
        dir.write("photos/2026-03-05.jpg", b"copy");
        dir.write("photos/other.jpg", b"other");
        let base = dir.path().join("db.sqlite3");
        let mut database = Database::open(&base).unwrap();
        let import = NewImport {
            started_at: 1,
            source_kind: "card",
            source_label: "LUMIX".to_owned(),
            source_uuid: None,
            source_path: "/card".to_owned(),
            destination: dir.path().join("photos").to_string_lossy().into_owned(),
            pattern: "{date}{ext}".to_owned(),
            template: None,
            upload: None,
        };
        let file = NewFile {
            shot: 0,
            source_path: "DCIM/100_PANA/P1021394.JPG".to_owned(),
            size: 4,
            mtime_ns: 1,
            taken: None,
            shift: 0,
            camera: None,
            key: None,
            target_path: "2026-03-05.jpg".to_owned(),
            session: Some("Hel".to_owned()),
        };
        let id = database.plan_import(&import, 0, |_| vec![file]).unwrap();
        let row = database.files(id).unwrap()[0].id;
        let copy = dir.path().join("photos/2026-03-05.jpg");
        let verified = Verified {
            target_path: "2026-03-05.jpg",
            copy: &copy,
            mtime_ns: None,
            sha1: "x",
            duplicate: false,
            warning: None,
        };
        database.mark_verified(row, &verified).unwrap();
        let asked = Asked {
            root: dir.path().join("photos"),
            deep: false,
            only: None,
        };
        let looked = look(&asked, Some(&base), &AtomicBool::new(false), |_, _| {}).unwrap();
        let media = |name: &str| {
            let file = looked.files.files.iter().find(|f| f.name == name).unwrap();
            file.media.clone().unwrap()
        };
        let copy = media("2026-03-05.jpg");
        assert_eq!(copy.original.as_deref(), Some("P1021394.JPG"));
        assert_eq!(copy.session, "Hel");
        assert_eq!(
            (media("other.jpg").original, media("other.jpg").session),
            (None, String::new())
        );
    }

    #[test]
    fn the_comments_of_gthumb_are_read_with_their_folder() {
        let dir = TestDir::new();
        dir.write("photos/P1.JPG", b"photo");
        dir.write("photos/.comments/P1.JPG.xml", b"<comment/>");
        dir.write("photos/.comments/notes.txt", b"notes");
        dir.write("photos/.comments/deeper/P1.JPG.xml", b"<comment/>");
        dir.write("photos/.hidden/P1.JPG.xml", b"<comment/>");
        dir.write("photos/sub/.comments/P2.JPG.xml", b"<comment/>");
        // Without the folders in it, but with its comments.
        let looked = look_at(&dir, false, None);
        assert_eq!(names(&looked), [".comments/P1.JPG.xml", "P1.JPG"]);
        let comment = looked.files.files.iter().find(|f| f.name == "P1.JPG.xml");
        assert!(comment.is_some_and(|c| c.media.is_none()));
        // The rest of it is in the way, and no more is read in it.
        let mut others = looked.files.others[Path::new(".comments")].clone();
        others.sort();
        assert_eq!(others, ["deeper", "notes.txt"]);
        let looked = look_at(&dir, true, None);
        assert_eq!(
            names(&looked),
            [".comments/P1.JPG.xml", "P1.JPG", "sub/.comments/P2.JPG.xml"]
        );
        assert_eq!(looked.shown.len(), 1);
    }
}
