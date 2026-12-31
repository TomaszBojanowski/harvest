// SPDX-License-Identifier: GPL-3.0-or-later

//! An import from a card in a temporary folder, with one thing made to
//! fail through [`Fs`] in each test.

use std::collections::BTreeMap;
use std::fs::{File, FileTimes};
use std::io::{Read, Write};
use std::os::unix::fs::MetadataExt;
use std::panic::{self, AssertUnwindSafe};
use std::sync::Mutex;
use std::sync::atomic::AtomicUsize;
use std::time::{Duration, Instant, UNIX_EPOCH};

use sha1::{Digest, Sha1};

use super::*;
use crate::clock_shift::Shifts;
use crate::copy::{CHUNK, RealFs};
use crate::dates::LocalTime;
use crate::db::DiskFile;
use crate::on_disk::{self, OnDisk};
use crate::scan::{DateSource, Taken};
use crate::testutil::TestDir;

const BASE_TIME: i64 = 1_792_000_000_000_000_000;

fn errno(code: i32) -> io::Error {
    io::Error::from_raw_os_error(code)
}

fn sum(bytes: &[u8]) -> String {
    Sha1::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// A card in `dir` with files of the given names and sizes.
struct Card {
    root: PathBuf,
    files: Vec<MediaFile>,
}

fn card(dir: &TestDir, files: &[(&str, usize)]) -> Card {
    let root = dir.path().join("card");
    let mut listed = Vec::new();
    for (i, (name, size)) in files.iter().enumerate() {
        let bytes: Vec<u8> = (0..*size).map(|b| ((b * 7 + i * 13) % 253) as u8).collect();
        let path = dir.write(&format!("card/DCIM/100/{name}"), &bytes);
        let mtime = BASE_TIME + i as i64 * 1_000_000_123;
        File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_times(
                FileTimes::new()
                    .set_modified(UNIX_EPOCH + Duration::from_nanos(mtime.cast_unsigned())),
            )
            .unwrap();
        let kind = if name.ends_with(".RW2") {
            Kind::Raw
        } else if name.ends_with(".MP4") {
            Kind::Video
        } else {
            Kind::Photo
        };
        let time = LocalTime::from_exif("2026:10:25 09:05:12", None).unwrap();
        listed.push(MediaFile {
            path,
            name: format!("100/{name}"),
            kind,
            size: *size as u64,
            mtime_ns: i128::from(mtime),
            key: on_disk::key(kind, *size as u64, Some(&time), Some("DC-S5M2"), None),
            on_disk: OnDisk::New,
            taken: Some(Taken::new(time, DateSource::Exif)),
            camera: Some("DC-S5M2".to_owned()),
            duration: None,
        });
    }
    Card {
        root,
        files: listed,
    }
}

/// One shot per file, but a `.RW2` goes with the file before it.
fn request(card: &Card, destination: &Path, pattern: &str) -> Request {
    let mut shots: Vec<ShotRequest> = Vec::new();
    for file in &card.files {
        if file.kind == Kind::Raw
            && let Some(last) = shots.last_mut()
        {
            last.files.push(file.clone());
        } else {
            shots.push(ShotRequest {
                files: vec![file.clone()],
                session: "Hel".to_owned(),
            });
        }
    }
    Request {
        source: SourceFacts {
            kind: "card",
            label: "LUMIX".to_owned(),
            uuid: Some("1234-ABCD".to_owned()),
            path: card.root.clone(),
        },
        destination: destination.to_owned(),
        pattern: pattern.to_owned(),
        video_pattern: None,
        shots,
        digits: 4,
        photos: "Photos".to_owned(),
        videos: "Videos".to_owned(),
        template: None,
        upload: None,
    }
}

fn database(dir: &TestDir) -> Database {
    Database::open(&dir.path().join("db/harvest.sqlite3")).unwrap()
}

/// The checks, the plan and the copying.
fn import<F: Fs>(
    fs: &F,
    database: &mut Database,
    request: &Request,
    stop: &AtomicBool,
) -> (i64, Outcome) {
    let checked = check(fs, request).unwrap();
    let id = plan(database, request, &checked, 1).unwrap();
    let outcome = run(
        fs,
        database,
        id,
        &request.source.path,
        &request.destination,
        64 * 1024,
        stop,
        &|_| {},
    )
    .unwrap();
    (id, outcome)
}

/// Every file under `root`, relative to it.
fn tree(root: &Path) -> Vec<String> {
    fn walk(folder: &Path, root: &Path, found: &mut Vec<String>) {
        let Ok(entries) = fs::read_dir(folder) else {
            return;
        };
        for entry in entries {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(&path, root, found);
            } else {
                found.push(path.strip_prefix(root).unwrap().display().to_string());
            }
        }
    }
    let mut found = Vec::new();
    walk(root, root, &mut found);
    found.sort();
    found
}

/// What the files under `root` are: sum, the three times, size and mode,
/// read without touching the time of access.
fn manifest(root: &Path) -> BTreeMap<String, String> {
    let mut result = BTreeMap::new();
    for name in tree(root) {
        let path = root.join(&name);
        let m = fs::metadata(&path).unwrap();
        let mut bytes = Vec::new();
        RealFs
            .open_source(&path)
            .unwrap()
            .read_to_end(&mut bytes)
            .unwrap();
        let state = format!(
            "{} m{}.{} a{}.{} c{}.{} {} {:o}",
            sum(&bytes),
            m.mtime(),
            m.mtime_nsec(),
            m.atime(),
            m.atime_nsec(),
            m.ctime(),
            m.ctime_nsec(),
            m.size(),
            m.mode(),
        );
        result.insert(name, state);
    }
    result
}

fn make_atime_old(root: &Path) {
    for name in tree(root) {
        let path = root.join(name);
        let modified = fs::metadata(&path).unwrap().modified().unwrap();
        File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_times(
                FileTimes::new()
                    .set_accessed(modified - Duration::from_secs(86_400))
                    .set_modified(modified),
            )
            .unwrap();
    }
}

const PAIR_AND_MORE: [(&str, usize); 4] = [
    ("P1.JPG", 200_000),
    ("P1.RW2", 300_000),
    ("P2.JPG", 150_000),
    ("P3.MP4", 500_000),
];

#[test]
fn an_import_copies_every_file_and_leaves_the_card_as_it_was() {
    let dir = TestDir::new();
    let card = card(&dir, &PAIR_AND_MORE);
    make_atime_old(&card.root);
    let before = manifest(&card.root);
    let destination = dir.path().join("out/new/folder");
    let request = request(&card, &destination, "{YYYY}/{date}/{name}{ext}");
    let mut db = database(&dir);
    let (id, outcome) = import(&RealFs, &mut db, &request, &AtomicBool::new(false));

    assert!(outcome.is_clean(), "{outcome:?}");
    assert_eq!(outcome.verified, 4);
    assert_eq!(db.import_state(id).unwrap(), Some(ImportState::Finished));
    assert_eq!(manifest(&card.root), before, "the card changed");
    assert_eq!(
        tree(&destination),
        [
            "2026/2026-10-25/P1.JPG",
            "2026/2026-10-25/P1.RW2",
            "2026/2026-10-25/P2.JPG",
            "2026/2026-10-25/P3.MP4",
        ]
    );
    for (file, record) in card.files.iter().zip(db.files(id).unwrap()) {
        let copy = destination.join(&record.target_path);
        let bytes = fs::read(&copy).unwrap();
        assert_eq!(bytes, fs::read(&file.path).unwrap());
        assert_eq!(record.sha1, Some(sum(&bytes)));
        assert_eq!(record.state, FileState::Verified);
        let m = fs::metadata(&copy).unwrap();
        assert_eq!(
            i128::from(m.mtime()) * 1_000_000_000 + i128::from(m.mtime_nsec()),
            file.mtime_ns
        );
    }
}

/// An `Fs` that says the free space and whether the disk is FAT.
struct Disk {
    free: u64,
    fat: bool,
}

impl Fs for Disk {
    fn free_space(&self, _: &Path) -> io::Result<u64> {
        Ok(self.free)
    }
    fn keeps_large_files(&self, _: &Path) -> io::Result<bool> {
        Ok(!self.fat)
    }
}

/// `{folder}` is the folder the file is in on the card, `{num}` the number
/// of its name.
#[test]
fn a_file_has_the_name_of_its_folder_on_the_card() {
    let dir = TestDir::new();
    let card = card(&dir, &[("P1021394.JPG", 10)]);
    let pattern = Pattern::parse("{folder}/{num}{ext|lower}").unwrap();
    let path = target_path(&pattern, &card.files[0], "", 1, 4, "Photos");
    assert_eq!(path, Path::new("100/1394.jpg"));
}

#[test]
fn the_margin_is_one_percent_of_the_import_and_at_least_100_mb() {
    assert_eq!(space_needed(0), 100_000_000);
    assert_eq!(space_needed(1_000_000_000), 1_100_000_000);
    // Above 10 GB one percent is more than 100 MB.
    assert_eq!(space_needed(20_000_000_000), 20_200_000_000);
    assert_eq!(space_needed(u64::MAX), u64::MAX);
}

/// The room an import needs is that of the files it is going to write:
/// one at its place on disk already takes none (D92).
#[test]
fn files_on_disk_already_need_no_room() {
    let dir = TestDir::new();
    let card = card(&dir, &[("P1.JPG", 1000), ("P2.JPG", 2000)]);
    let destination = dir.path().join("out");
    let request = request(&card, &destination, "{name}{ext}");
    let mut db = database(&dir);
    let (_, first) = import(&RealFs, &mut db, &request, &AtomicBool::new(false));
    assert!(first.is_clean(), "{first:?}");
    let disk = |free| Disk { free, fat: false };
    assert!(check(&disk(0), &request).is_ok());
    // Its copy gone, one is to be written again.
    fs::remove_file(destination.join("P2.JPG")).unwrap();
    assert!(check(&disk(space_needed(2000)), &request).is_ok());
    let short = space_needed(2000) - 1;
    assert!(matches!(
        check(&disk(short), &request),
        Err(Refused::NoSpace { needed, .. }) if needed == space_needed(2000)
    ));
}

#[test]
fn an_import_that_does_not_fit_with_its_margin_does_not_start() {
    let dir = TestDir::new();
    let card = card(&dir, &[("P1.JPG", 1000)]);
    let mut request = request(&card, dir.path(), "{name}{ext}");
    request.shots[0].files[0].size = 20_000_000_000;
    let needed = 20_200_000_000;
    let enough = Disk {
        free: needed,
        fat: false,
    };
    assert!(check(&enough, &request).is_ok());
    let short = Disk {
        free: needed - 1,
        fat: false,
    };
    let refused = check(&short, &request);
    assert!(
        matches!(refused, Err(Refused::NoSpace { needed: 20_200_000_000, free }) if free == needed - 1),
        "{refused:?}"
    );
}

#[test]
fn files_over_the_limit_of_fat_are_named_before_the_start() {
    let dir = TestDir::new();
    let card = card(&dir, &[("P1.MP4", 10), ("P2.MP4", 10), ("P3.JPG", 10)]);
    let mut request = request(&card, dir.path(), "{name}{ext}");
    request.shots[0].files[0].size = FAT_MAX_FILE + 1;
    request.shots[1].files[0].size = FAT_MAX_FILE;
    request.shots[2].files[0].size = 5_000_000_000;
    let fat = Disk {
        free: u64::MAX / 2,
        fat: true,
    };
    match check(&fat, &request) {
        Err(Refused::TooLargeForFat(names)) => {
            assert_eq!(names, ["100/P1.MP4", "100/P3.JPG"]);
        }
        other => panic!("{other:?}"),
    }
    let exfat = Disk {
        free: u64::MAX / 2,
        fat: false,
    };
    assert!(check(&exfat, &request).is_ok());
}

/// A destination without room for the files of its check is told with
/// what the system said, not with words of the copying of the app.
#[test]
fn a_destination_full_at_its_check_says_what_the_system_said() {
    struct NoRoom;
    impl Fs for NoRoom {
        fn rename_no_replace(&self, _: &Path, _: &Path) -> io::Result<()> {
            Err(errno(libc::ENOSPC))
        }
    }
    let dir = TestDir::new();
    let card = card(&dir, &[("P1.JPG", 1000)]);
    let destination = dir.path().join("out");
    fs::create_dir_all(&destination).unwrap();
    let request = request(&card, &destination, "{name}{ext}");
    let refused = check(&NoRoom, &request);
    assert!(
        matches!(&refused, Err(Refused::Destination(e)) if e.raw_os_error() == Some(libc::ENOSPC)),
        "{refused:?}"
    );
    assert!(tree(&destination).is_empty());
}

#[test]
fn a_destination_that_cannot_refuse_stops_the_import_before_the_start() {
    struct NeitherWorks;
    impl Fs for NeitherWorks {
        fn rename_no_replace(&self, _: &Path, _: &Path) -> io::Result<()> {
            Err(errno(libc::EINVAL))
        }
        fn hard_link(&self, _: &Path, _: &Path) -> io::Result<()> {
            Err(errno(libc::EPERM))
        }
    }
    let dir = TestDir::new();
    let card = card(&dir, &[("P1.JPG", 1000)]);
    let destination = dir.path().join("out");
    fs::create_dir_all(&destination).unwrap();
    let request = request(&card, &destination, "{name}{ext}");
    let refused = check(&NeitherWorks, &request);
    assert!(
        matches!(refused, Err(Refused::CannotKeepFiles)),
        "{refused:?}"
    );
    assert!(tree(&destination).is_empty());
}

#[test]
fn a_pattern_with_a_session_needs_a_name_for_each() {
    let dir = TestDir::new();
    let card = card(&dir, &[("P1.JPG", 10), ("P2.JPG", 10)]);
    let mut request = request(&card, dir.path(), "{session}/{name}{ext}");
    assert!(check(&RealFs, &request).is_ok());
    request.shots[1].session = "  ".to_owned();
    let refused = check(&RealFs, &request);
    assert!(
        matches!(refused, Err(Refused::SessionsWithoutName(1))),
        "{refused:?}"
    );
    request.pattern = "{name}{ext}".to_owned();
    assert!(check(&RealFs, &request).is_ok());
}

#[test]
fn a_destination_to_be_made_is_measured_on_what_is_there() {
    let dir = TestDir::new();
    let missing = dir.path().join("a/b/c");
    assert_eq!(existing_folder(&missing), Some(dir.path()));
    fs::create_dir_all(dir.path().join("a")).unwrap();
    assert_eq!(
        existing_folder(&missing),
        Some(dir.path().join("a").as_path())
    );
    assert_eq!(existing_folder(dir.path()), Some(dir.path()));
}

#[test]
fn a_pattern_that_cannot_work_stops_the_import() {
    let dir = TestDir::new();
    let card = card(&dir, &[("P1.JPG", 10)]);
    let request = request(&card, dir.path(), "{date}/{name}");
    let refused = check(&RealFs, &request);
    assert!(
        matches!(refused, Err(Refused::Pattern(PatternError::NoExtension))),
        "{refused:?}"
    );
}

#[test]
fn a_destination_that_cannot_be_read_stops_the_import() {
    struct Unreadable;
    impl Fs for Unreadable {
        fn free_space(&self, _: &Path) -> io::Result<u64> {
            Err(errno(libc::EACCES))
        }
    }
    let dir = TestDir::new();
    let card = card(&dir, &[("P1.JPG", 10)]);
    let request = request(&card, dir.path(), "{name}{ext}");
    let refused = check(&Unreadable, &request);
    assert!(
        matches!(&refused, Err(Refused::Destination(e)) if e.raw_os_error() == Some(libc::EACCES)),
        "{refused:?}"
    );
}

#[test]
fn a_destination_without_the_right_to_write_stops_before_the_start() {
    use std::os::unix::fs::PermissionsExt;
    let dir = TestDir::new();
    let card = card(&dir, &[("P1.JPG", 10)]);
    let destination = dir.path().join("out");
    fs::create_dir(&destination).unwrap();
    fs::set_permissions(&destination, fs::Permissions::from_mode(0o555)).unwrap();
    let request = request(&card, &destination, "{YYYY}/{name}{ext}");
    let refused = check(&RealFs, &request);
    fs::set_permissions(&destination, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(
        matches!(&refused, Err(Refused::Destination(e)) if e.raw_os_error() == Some(libc::EACCES)),
        "{refused:?}"
    );
    assert!(tree(&destination).is_empty());
}

/// Names not in UTF-8, as in an old archive in ISO-8859-2: named before the
/// start, with replacement characters, and not copied; the rest goes on.
#[test]
fn names_not_in_utf8_are_named_before_the_start_and_not_copied() {
    use std::os::unix::ffi::OsStrExt;
    let dir = TestDir::new();
    let names = ["P1.JPG", "P2.JPG", "P3.JPG", "P4.JPG", "P5.JPG"];
    let mut card = card(&dir, &names.map(|n| (n, 1000)));
    // „łód”, „żółw” and „gęś” in ISO-8859-2.
    let odd: [&[u8]; 3] = [b"\xb3\xf3d.JPG", b"\xbf\xf3\xb3w.JPG", b"g\xeas\xb6.JPG"];
    for (file, name) in card.files[1..4].iter_mut().zip(odd) {
        let path = file.path.with_file_name(std::ffi::OsStr::from_bytes(name));
        fs::rename(&file.path, &path).unwrap();
        file.name = format!("100/{}", path.file_name().unwrap().to_string_lossy());
        file.path = path;
    }
    assert_eq!(
        badly_named_files(card.files.iter()),
        [
            "100/\u{fffd}\u{fffd}d.JPG",
            "100/\u{fffd}\u{fffd}w.JPG",
            "100/g\u{fffd}s\u{fffd}.JPG"
        ]
    );
    let destination = dir.path().join("out");
    let request = request(&card, &destination, "{name}{ext}");
    let mut db = database(&dir);
    let (id, outcome) = import(&RealFs, &mut db, &request, &AtomicBool::new(false));
    assert!(!outcome.interrupted, "{outcome:?}");
    assert_eq!(
        (
            outcome.verified,
            outcome.errors,
            outcome.pending,
            outcome.to_try_again
        ),
        (2, 3, 0, 0),
        "{outcome:?}"
    );
    let files = db.files(id).unwrap();
    assert!(
        files[1..4]
            .iter()
            .all(|f| f.error.as_deref() == Some(ISSUE_NAME)),
        "{files:?}"
    );
    assert_eq!(tree(&destination), ["P1.JPG", "P5.JPG"]);
    assert!(card.files[1..4].iter().all(|f| f.path.exists()));
}

#[test]
fn a_file_of_0_bytes_is_named_before_the_start_and_not_copied() {
    let dir = TestDir::new();
    let card = card(&dir, &[("P1.JPG", 0), ("P2.JPG", 1000)]);
    let destination = dir.path().join("out");
    let request = request(&card, &destination, "{name}{ext}");
    assert_eq!(empty_files(card.files.iter()), ["100/P1.JPG"]);
    let mut db = database(&dir);
    let (id, outcome) = import(&RealFs, &mut db, &request, &AtomicBool::new(false));
    assert_eq!((outcome.verified, outcome.errors), (1, 1));
    assert!(!outcome.is_clean());
    assert_eq!(db.files(id).unwrap()[0].error.as_deref(), Some(ISSUE_EMPTY));
    assert_eq!(tree(&destination), ["P2.JPG"]);
}

/// The video of a Live Photo takes the time, the number and the name of its
/// photo with its own extension, also where the videos have a pattern of
/// their own; a video of its own does not (D97).
#[test]
fn the_video_of_a_live_photo_goes_with_its_photo() {
    let dir = TestDir::new();
    let mut card = card(
        &dir,
        &[
            ("IMG_0001.HEIC", 1000),
            ("IMG_0001.MOV", 2000),
            ("IMG_0002.MOV", 3000),
        ],
    );
    // A video of the photo starts before the photo is taken.
    let earlier = LocalTime::from_exif("2026:10:25 09:05:10", None).unwrap();
    for file in &mut card.files[1..] {
        file.kind = Kind::Video;
        file.taken = Some(Taken::new(earlier.clone(), DateSource::Video));
    }
    let destination = dir.path().join("out");
    let mut request = request(&card, &destination, "{HH}{mm}{ss}_{counter}{ext|lower}");
    request.video_pattern = Some("Filmy/{name}{ext}".to_owned());
    let video = request.shots.remove(1).files.remove(0);
    request.shots[0].files.push(video);
    let mut db = database(&dir);
    let (_, outcome) = import(&RealFs, &mut db, &request, &AtomicBool::new(false));
    assert!(outcome.is_clean(), "{outcome:?}");
    assert_eq!(
        tree(&destination),
        ["090512_0001.heic", "090512_0001.mov", "Filmy/IMG_0002.MOV"]
    );
}

#[test]
fn a_pair_shares_one_number_and_the_counter_goes_on() {
    let dir = TestDir::new();
    let card = card(&dir, &PAIR_AND_MORE);
    let destination = dir.path().join("out");
    let request = request(&card, &destination, "{counter}{ext}");
    let mut db = database(&dir);
    let stop = AtomicBool::new(false);
    import(&RealFs, &mut db, &request, &stop);
    assert_eq!(
        tree(&destination),
        ["0001.JPG", "0001.RW2", "0002.JPG", "0003.MP4"]
    );
    assert_eq!(db.next_number().unwrap(), 4);
    // The next import goes on from there.
    import(&RealFs, &mut db, &request, &stop);
    assert_eq!(db.next_number().unwrap(), 7);
    assert!(tree(&destination).contains(&"0006.MP4".to_owned()));
}

/// The videos go by their own pattern; only the shots of a pattern with
/// the counter take its numbers, and only those of one with `{session}`
/// need a name.
#[test]
fn videos_go_by_a_pattern_of_their_own() {
    let dir = TestDir::new();
    let card = card(
        &dir,
        &[
            ("P1.JPG", 100),
            ("P2.MP4", 200),
            ("P3.JPG", 300),
            ("P4.MP4", 400),
        ],
    );
    let destination = dir.path().join("out");
    let mut request = request(&card, &destination, "{counter}{ext}");
    request.video_pattern = Some("{type}/{session} {name}{ext}".to_owned());
    for shot in [0, 2] {
        request.shots[shot].session.clear();
    }
    let mut db = database(&dir);
    import(&RealFs, &mut db, &request, &AtomicBool::new(false));
    assert_eq!(
        tree(&destination),
        [
            "0001.JPG",
            "0002.JPG",
            "Videos/Hel P2.MP4",
            "Videos/Hel P4.MP4"
        ]
    );
    assert_eq!(db.next_number().unwrap(), 3);
    request.shots[1].session.clear();
    let refused = check(&RealFs, &request);
    assert!(
        matches!(refused, Err(Refused::SessionsWithoutName(1))),
        "{refused:?}"
    );
    request.video_pattern = Some("{nope}{ext}".to_owned());
    assert!(matches!(
        check(&RealFs, &request),
        Err(Refused::Pattern(PatternError::UnknownToken(_)))
    ));
}

#[test]
fn an_import_without_a_counter_takes_no_numbers() {
    let dir = TestDir::new();
    let card = card(&dir, &[("P1.JPG", 10)]);
    let request = request(&card, &dir.path().join("out"), "{name}{ext}");
    let mut db = database(&dir);
    import(&RealFs, &mut db, &request, &AtomicBool::new(false));
    assert_eq!(db.next_number().unwrap(), 1);
}

#[test]
fn names_differing_only_by_case_get_a_suffix() {
    let dir = TestDir::new();
    let card = card(&dir, &[("P1.JPG", 100), ("p1.jpg", 200)]);
    let destination = dir.path().join("out");
    let request = request(&card, &destination, "{name}{ext}");
    let mut db = database(&dir);
    let (_, outcome) = import(&RealFs, &mut db, &request, &AtomicBool::new(false));
    assert!(outcome.is_clean(), "{outcome:?}");
    assert_eq!(tree(&destination), ["P1.JPG", "p1-1.jpg"]);
}

#[test]
fn a_file_of_another_size_at_the_name_moves_the_whole_pair() {
    let dir = TestDir::new();
    let card = card(&dir, &PAIR_AND_MORE[..2]);
    let destination = dir.path().join("out");
    fs::create_dir_all(&destination).unwrap();
    fs::write(destination.join("P1.RW2"), b"another file").unwrap();
    let request = request(&card, &destination, "{name}{ext}");
    let mut db = database(&dir);
    let (_, outcome) = import(&RealFs, &mut db, &request, &AtomicBool::new(false));
    assert!(outcome.is_clean(), "{outcome:?}");
    assert_eq!(tree(&destination), ["P1-1.JPG", "P1-1.RW2", "P1.RW2"]);
    assert_eq!(
        fs::read(destination.join("P1.RW2")).unwrap(),
        b"another file"
    );
}

#[test]
fn a_file_already_there_is_a_duplicate_once_both_were_read() {
    let dir = TestDir::new();
    let card = card(&dir, &[("P1.JPG", 100_000), ("P2.JPG", 50_000)]);
    let destination = dir.path().join("out");
    fs::create_dir_all(&destination).unwrap();
    let copy = destination.join("P1.JPG");
    fs::copy(&card.files[0].path, &copy).unwrap();
    let before = fs::metadata(&copy).unwrap();
    let request = request(&card, &destination, "{name}{ext}");
    let mut db = database(&dir);
    let (id, outcome) = import(&RealFs, &mut db, &request, &AtomicBool::new(false));
    assert_eq!((outcome.verified, outcome.duplicates), (2, 1));
    assert!(outcome.is_clean(), "{outcome:?}");
    let records = db.files(id).unwrap();
    assert!(records[0].duplicate);
    assert_eq!(
        records[0].sha1,
        Some(sum(&fs::read(&card.files[0].path).unwrap()))
    );
    assert!(!records[1].duplicate);
    // Compared, not written.
    let after = fs::metadata(&copy).unwrap();
    assert_eq!(after.ino(), before.ino());
    assert_eq!(after.mtime_nsec(), before.mtime_nsec());
    assert_eq!(tree(&destination), ["P1.JPG", "P2.JPG"]);
}

#[test]
fn a_file_of_the_same_size_and_other_content_is_no_duplicate() {
    let dir = TestDir::new();
    let card = card(&dir, &[("P1.JPG", 10_000)]);
    let destination = dir.path().join("out");
    fs::create_dir_all(&destination).unwrap();
    let other = vec![9; 10_000];
    fs::write(destination.join("P1.JPG"), &other).unwrap();
    let request = request(&card, &destination, "{name}{ext}");
    let mut db = database(&dir);
    let (id, outcome) = import(&RealFs, &mut db, &request, &AtomicBool::new(false));
    assert_eq!((outcome.verified, outcome.duplicates), (1, 0));
    assert_eq!(db.files(id).unwrap()[0].target_path, "P1-1.JPG");
    assert_eq!(fs::read(destination.join("P1.JPG")).unwrap(), other);
    assert_eq!(
        fs::read(destination.join("P1-1.JPG")).unwrap(),
        fs::read(&card.files[0].path).unwrap()
    );
}

/// Counts what is written and how often each file of the card is opened.
#[derive(Default)]
struct Counts {
    writes: Mutex<u32>,
    opened: Mutex<BTreeMap<PathBuf, u32>>,
}

impl Fs for Counts {
    fn open_source(&self, path: &Path) -> io::Result<File> {
        *self
            .opened
            .lock()
            .unwrap()
            .entry(path.to_owned())
            .or_default() += 1;
        RealFs.open_source(path)
    }

    fn write_part(&self, part: &mut File, data: &[u8]) -> io::Result<()> {
        *self.writes.lock().unwrap() += 1;
        part.write_all(data)
    }
}

/// Every folder under `root`, with the time it last changed: a file made
/// and removed in a folder changes it.
fn folder_times(root: &Path) -> BTreeMap<PathBuf, (i64, i64)> {
    let mut found = BTreeMap::new();
    let mut folders = vec![root.to_owned()];
    while let Some(folder) = folders.pop() {
        let m = fs::metadata(&folder).unwrap();
        found.insert(folder.clone(), (m.mtime(), m.mtime_nsec()));
        for entry in fs::read_dir(&folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
            }
        }
    }
    found
}

#[test]
fn importing_a_card_again_writes_nothing_at_all() {
    let dir = TestDir::new();
    let card = card(&dir, &PAIR_AND_MORE);
    let destination = dir.path().join("out");
    let request = request(&card, &destination, "{YYYY}/{date}/{name}{ext}");
    let mut db = database(&dir);
    let stop = AtomicBool::new(false);
    import(&RealFs, &mut db, &request, &stop);
    let files = tree(&destination);
    let contents = manifest(&destination);
    let folders = folder_times(&destination);

    let counts = Counts::default();
    let (id, outcome) = import(&counts, &mut db, &request, &stop);
    assert!(outcome.is_clean(), "{outcome:?}");
    assert_eq!((outcome.verified, outcome.duplicates), (4, 4));
    assert_eq!(*counts.writes.lock().unwrap(), 0, "bytes were written");
    // No file was made there, not even for a moment.
    assert_eq!(folder_times(&destination), folders);
    assert_eq!(tree(&destination), files);
    assert_eq!(manifest(&destination), contents);
    // Each file of the card was read once, for its sum.
    assert!(counts.opened.lock().unwrap().values().all(|&n| n == 1));
    assert!(
        db.files(id)
            .unwrap()
            .iter()
            .all(|f| f.duplicate && f.sha1.is_some())
    );
}

#[test]
fn every_copy_joins_the_photos_on_disk_with_its_key_and_sum() {
    let dir = TestDir::new();
    let card = card(&dir, &PAIR_AND_MORE);
    let destination = dir.path().join("out");
    let request = request(&card, &destination, "{YYYY}/{date}/{name}{ext}");
    let mut db = database(&dir);
    let stop = AtomicBool::new(false);
    let (first, _) = import(&RealFs, &mut db, &request, &stop);
    let expected = |db: &Database, id| -> Vec<DiskFile> {
        let mut rows: Vec<DiskFile> = card
            .files
            .iter()
            .zip(db.files(id).unwrap())
            .map(|(file, record)| {
                let copy = destination.join(&record.target_path);
                DiskFile {
                    path: copy.display().to_string(),
                    size: file.size,
                    mtime_ns: on_disk::mtime_ns(&fs::metadata(&copy).unwrap()),
                    key: file.key.clone(),
                    sha1: record.sha1,
                }
            })
            .collect();
        rows.sort_by(|a, b| a.path.cmp(&b.path));
        rows
    };
    let photos = db.photos_on_disk().unwrap();
    assert_eq!(photos, expected(&db, first));
    assert!(
        photos
            .iter()
            .all(|p| p.mtime_ns.is_some() && p.sha1.is_some())
    );
    assert_eq!(
        photos.iter().filter(|p| p.key.is_some()).count(),
        3,
        "{photos:?}"
    );

    // Found there again, once each.
    let (again, outcome) = import(&RealFs, &mut db, &request, &stop);
    assert_eq!(outcome.duplicates, 4);
    assert_eq!(db.photos_on_disk().unwrap(), expected(&db, again));
}

/// A shot known among the photos on disk, by its key or by its contents,
/// counts only by what this import reads of it (D47).
#[test]
fn a_shot_known_on_disk_counts_only_by_what_this_import_reads() {
    use std::os::unix::fs::PermissionsExt;
    let dir = TestDir::new();
    let mut card = card(&dir, &PAIR_AND_MORE);
    let destination = dir.path().join("out");
    let pattern = "{YYYY}/{date}/{name}{ext}";
    let mut db = database(&dir);
    let stop = AtomicBool::new(false);
    import(
        &RealFs,
        &mut db,
        &request(&card, &destination, pattern),
        &stop,
    );
    on_disk::recognize(&db, &mut card.files, &AtomicBool::new(false)).unwrap();
    let known: Vec<bool> = card
        .files
        .iter()
        .map(|f| matches!(f.on_disk, OnDisk::There(_)))
        .collect();
    // The video of this card has no time of its own: known by its contents.
    assert_eq!(card.files.iter().filter(|f| f.key.is_none()).count(), 1);
    assert_eq!(known, [true; 4]);

    let locked = card.files[2].path.clone();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
    let (id, outcome) = import(
        &RealFs,
        &mut db,
        &request(&card, &destination, pattern),
        &stop,
    );
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!((outcome.verified, outcome.errors), (3, 1), "{outcome:?}");
    let files = db.files(id).unwrap();
    assert_eq!(
        (files[2].state, files[2].sha1.as_deref(), files[2].duplicate),
        (FileState::Error, None, false)
    );
    for (i, file) in files.iter().enumerate() {
        if i != 2 {
            assert!(file.duplicate && file.sha1.is_some(), "{file:?}");
        }
    }
}

/// After an import the files it verified are on disk at their copies at
/// once, without a scan of the card; a file that failed stays new (D46).
#[test]
fn the_files_an_import_verified_are_on_disk_at_once_and_one_that_failed_is_not() {
    use std::os::unix::fs::PermissionsExt;
    let dir = TestDir::new();
    let mut card = card(&dir, &PAIR_AND_MORE);
    let destination = dir.path().join("out");
    let request = request(&card, &destination, "{YYYY}/{date}/{name}{ext}");
    let mut db = database(&dir);
    let locked = card.files[2].path.clone();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
    let (id, outcome) = import(&RealFs, &mut db, &request, &AtomicBool::new(false));
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!((outcome.verified, outcome.errors), (3, 1), "{outcome:?}");
    let records = db.files(id).unwrap();
    let noted = note_copies(&mut card.files, &card.root, &destination, &records);
    let on_disk: Vec<OnDisk> = card.files.iter().map(|f| f.on_disk.clone()).collect();
    let copy = |name: &str| OnDisk::There(destination.join("2026/2026-10-25").join(name));
    assert_eq!(
        on_disk,
        [copy("P1.JPG"), copy("P1.RW2"), OnDisk::New, copy("P3.MP4")]
    );
    let mut noted: Vec<PathBuf> = noted.into_iter().collect();
    noted.sort();
    let expected: Vec<PathBuf> = [0, 1, 3]
        .iter()
        .map(|&i| card.files[i].path.clone())
        .collect();
    assert_eq!(noted, expected);
}

/// A copy of `file` of the card at `copy`, known among the photos on disk
/// by the key of `file`, of `size` bytes.
fn known_copy(db: &mut Database, file: &MediaFile, copy: &Path, size: u64) {
    fs::create_dir_all(copy.parent().unwrap()).unwrap();
    fs::copy(&file.path, copy).unwrap();
    db.put_on_disk(&[DiskFile {
        path: copy.display().to_string(),
        size,
        mtime_ns: Some(1),
        key: file.key.clone(),
        sha1: None,
    }])
    .unwrap();
}

const TWO_PAIRS: [(&str, usize); 4] = [
    ("P1.JPG", 200_000),
    ("P1.RW2", 300_000),
    ("P2.JPG", 150_000),
    ("P2.RW2", 250_000),
];

/// The file of a pair missing from the disk goes next to the copy of the
/// other, under its base name, and the copy is found there without a write
/// (D46).
#[test]
fn a_pair_with_one_file_on_disk_gets_the_other_next_to_its_copy() {
    let dir = TestDir::new();
    let card = card(&dir, &TWO_PAIRS);
    let destination = dir.path().join("out");
    let mut db = database(&dir);
    // Copied once under other names, the JPEG of one and the RAW of the other.
    let jpeg = destination.join("2024/IMG_0001.JPG");
    let raw = destination.join("2024/IMG_0002.RW2");
    known_copy(&mut db, &card.files[0], &jpeg, card.files[0].size);
    known_copy(&mut db, &card.files[3], &raw, card.files[3].size);
    let before = (inode(&jpeg), inode(&raw));
    let request = request(&card, &destination, "{YYYY}/{date}/{name}{ext}");
    let (id, outcome) = import(&RealFs, &mut db, &request, &AtomicBool::new(false));
    assert!(outcome.is_clean(), "{outcome:?}");
    assert_eq!(
        tree(&destination),
        [
            "2024/IMG_0001.JPG",
            "2024/IMG_0001.RW2",
            "2024/IMG_0002.JPG",
            "2024/IMG_0002.RW2"
        ]
    );
    let records = db.files(id).unwrap();
    let duplicates: Vec<bool> = records.iter().map(|r| r.duplicate).collect();
    assert_eq!(duplicates, [true, false, false, true]);
    assert_eq!((inode(&jpeg), inode(&raw)), before);
    for (file, record) in card.files.iter().zip(&records) {
        assert_eq!(
            fs::read(destination.join(&record.target_path)).unwrap(),
            fs::read(&file.path).unwrap()
        );
    }
}

/// Without the RAW files of pairs only their JPEGs are planned, also next
/// to a JPEG on disk; a RAW file on its own is imported either way (D65).
#[test]
fn the_switch_of_raw_leaves_the_raw_files_of_pairs_on_the_card() {
    for import_raw in [true, false] {
        let dir = TestDir::new();
        let mut card = card(
            &dir,
            &[
                ("P1.JPG", 1000),
                ("P1.RW2", 2000),
                ("P2.JPG", 3000),
                ("P2.RW2", 4000),
                ("P3.RW2", 5000),
            ],
        );
        let destination = dir.path().join("out");
        let mut db = database(&dir);
        // The JPEG of one is on disk, under another name.
        let jpeg = destination.join("2024/IMG_0002.JPG");
        known_copy(&mut db, &card.files[2], &jpeg, card.files[2].size);
        on_disk::recognize(&db, &mut card.files, &AtomicBool::new(false)).unwrap();
        let shots = crate::shots::shots(&card.files, import_raw);
        let imported: Vec<bool> = shots.iter().map(|s| s.imported()).collect();
        assert_eq!(imported, [false, !import_raw, false]);
        // As selected at first.
        let mut request = request(&card, &destination, "{name}{ext}");
        request.shots = shots
            .iter()
            .filter(|s| !s.imported())
            .map(|shot| ShotRequest {
                files: shot.files().cloned().collect(),
                session: String::new(),
            })
            .collect();
        let (_, outcome) = import(&RealFs, &mut db, &request, &AtomicBool::new(false));
        assert!(outcome.is_clean(), "{outcome:?}");
        let expected: &[&str] = if import_raw {
            &[
                "2024/IMG_0002.JPG",
                "2024/IMG_0002.RW2",
                "P1.JPG",
                "P1.RW2",
                "P3.RW2",
            ]
        } else {
            &["2024/IMG_0002.JPG", "P1.JPG", "P3.RW2"]
        };
        assert_eq!(tree(&destination), expected, "import_raw {import_raw}");
    }
}

/// Another file under the name next to the copy stays as it is: the RAW
/// goes where the pattern says, with a suffix of its own when that name is
/// taken too, and the JPEG stays its copy (D46).
#[test]
fn a_name_next_to_the_copy_taken_by_another_file_sends_the_raw_by_the_pattern() {
    let dir = TestDir::new();
    let card = card(&dir, &PAIR_AND_MORE[..2]);
    let destination = dir.path().join("out");
    let mut db = database(&dir);
    let jpeg = destination.join("2024/IMG_0001.JPG");
    known_copy(&mut db, &card.files[0], &jpeg, card.files[0].size);
    let others = ["2024/IMG_0001.RW2", "2026/2026-10-25/P1.RW2"];
    for other in others {
        dir.write(&format!("out/{other}"), b"another file");
    }
    let request = request(&card, &destination, "{YYYY}/{date}/{name}{ext}");
    let (id, outcome) = import(&RealFs, &mut db, &request, &AtomicBool::new(false));
    assert!(outcome.is_clean(), "{outcome:?}");
    assert_eq!(
        tree(&destination),
        [
            "2024/IMG_0001.JPG",
            "2024/IMG_0001.RW2",
            "2026/2026-10-25/P1-1.RW2",
            "2026/2026-10-25/P1.RW2"
        ]
    );
    for other in others {
        assert_eq!(fs::read(destination.join(other)).unwrap(), b"another file");
    }
    let targets: Vec<(String, bool)> = db
        .files(id)
        .unwrap()
        .into_iter()
        .map(|r| (r.target_path, r.duplicate))
        .collect();
    assert_eq!(
        targets,
        [
            ("2024/IMG_0001.JPG".to_owned(), true),
            ("2026/2026-10-25/P1-1.RW2".to_owned(), false)
        ]
    );
}

/// Of several copies with the key, the one in place under the destination
/// that comes first by path takes the RAW, whatever order they were found
/// in (D46).
#[test]
fn of_several_copies_the_first_in_place_under_the_destination_is_the_one() {
    let dir = TestDir::new();
    let card = card(&dir, &PAIR_AND_MORE[..2]);
    let destination = dir.path().join("out");
    let mut db = database(&dir);
    let size = card.files[0].size;
    let jpeg = &card.files[0];
    known_copy(&mut db, jpeg, &destination.join("b/IMG_0001.JPG"), size);
    known_copy(&mut db, jpeg, &destination.join("a/IMG_0001.JPG"), size);
    // Out of the destination, and one of another size than it was.
    known_copy(
        &mut db,
        jpeg,
        &dir.path().join("elsewhere/IMG_0001.JPG"),
        size,
    );
    let changed = destination.join("0/IMG_0001.JPG");
    known_copy(&mut db, jpeg, &changed, size);
    fs::write(&changed, b"changed since").unwrap();
    let request = request(&card, &destination, "{YYYY}/{date}/{name}{ext}");
    let (id, outcome) = import(&RealFs, &mut db, &request, &AtomicBool::new(false));
    assert!(outcome.is_clean(), "{outcome:?}");
    assert_eq!(
        tree(&destination),
        [
            "0/IMG_0001.JPG",
            "a/IMG_0001.JPG",
            "a/IMG_0001.RW2",
            "b/IMG_0001.JPG"
        ]
    );
    let targets: Vec<String> = db
        .files(id)
        .unwrap()
        .into_iter()
        .map(|r| r.target_path)
        .collect();
    assert_eq!(targets, ["a/IMG_0001.JPG", "a/IMG_0001.RW2"]);
}

#[test]
fn the_same_size_and_other_content_reads_the_card_again_and_copies() {
    let dir = TestDir::new();
    let card = card(&dir, &[("P1.JPG", 10_000), ("P2.JPG", 5_000)]);
    let destination = dir.path().join("out");
    fs::create_dir_all(&destination).unwrap();
    let other = vec![9; 10_000];
    fs::write(destination.join("P1.JPG"), &other).unwrap();
    let request = request(&card, &destination, "{name}{ext}");
    let counts = Counts::default();
    let mut db = database(&dir);
    let (_, outcome) = import(&counts, &mut db, &request, &AtomicBool::new(false));
    assert!(outcome.is_clean(), "{outcome:?}");
    assert_eq!(outcome.duplicates, 0);
    assert_eq!(tree(&destination), ["P1-1.JPG", "P1.JPG", "P2.JPG"]);
    assert_eq!(fs::read(destination.join("P1.JPG")).unwrap(), other);
    assert_eq!(
        fs::read(destination.join("P1-1.JPG")).unwrap(),
        fs::read(&card.files[0].path).unwrap()
    );
    let opened = counts.opened.lock().unwrap();
    assert_eq!(opened[&card.files[0].path], 2, "the exception to one read");
    assert_eq!(opened[&card.files[1].path], 1);
}

/// Another program takes the name of `taken` just before the rename.
struct TakesTheName {
    taken: PathBuf,
    done: Mutex<bool>,
}

impl Fs for TakesTheName {
    fn rename_no_replace(&self, from: &Path, to: &Path) -> io::Result<()> {
        let mut done = self.done.lock().unwrap();
        if to == self.taken && !*done {
            *done = true;
            fs::write(to, b"someone else")?;
        }
        drop(done);
        RealFs.rename_no_replace(from, to)
    }
}

#[test]
fn a_name_taken_during_the_import_moves_the_rest_of_the_pair() {
    let dir = TestDir::new();
    let card = card(&dir, &PAIR_AND_MORE[..2]);
    let destination = dir.path().join("out");
    let request = request(&card, &destination, "{name}{ext}");
    let fs_taken = TakesTheName {
        taken: destination.join("P1.JPG"),
        done: Mutex::new(false),
    };
    let mut db = database(&dir);
    let (_, outcome) = import(&fs_taken, &mut db, &request, &AtomicBool::new(false));
    assert!(outcome.is_clean(), "{outcome:?}");
    assert_eq!(tree(&destination), ["P1-1.JPG", "P1-1.RW2", "P1.JPG"]);
    assert_eq!(
        fs::read(destination.join("P1.JPG")).unwrap(),
        b"someone else"
    );
}

/// The database cannot note the next name of a copy whose name was taken:
/// the import fails as with any error of its database, not as a copy that
/// could not be written.
#[test]
fn a_database_that_cannot_note_a_new_name_fails_the_import() {
    let dir = TestDir::new();
    let card = card(&dir, &PAIR_AND_MORE[..2]);
    let destination = dir.path().join("out");
    let request = request(&card, &destination, "{name}{ext}");
    let fs_taken = TakesTheName {
        taken: destination.join("P1.JPG"),
        done: Mutex::new(false),
    };
    let mut db = database(&dir);
    db.execute_for_test(
        "CREATE TRIGGER full BEFORE UPDATE OF target_path ON files
         WHEN NEW.target_path LIKE '%-1.%'
         BEGIN SELECT RAISE(ABORT, 'database or disk is full'); END;",
    );
    let checked = check(&fs_taken, &request).unwrap();
    let id = plan(&mut db, &request, &checked, 1).unwrap();
    let stop = AtomicBool::new(false);
    let path = &request.source.path;
    let ran = run(
        &fs_taken,
        &db,
        id,
        path,
        &destination,
        64 * 1024,
        &stop,
        &|_| {},
    );
    assert!(ran.is_err(), "{ran:?}");
}

/// Puts a file of its own, of `size` bytes, at `taken` when the import
/// first reads the card: after the plan, before the copy gets its name.
struct PutsAFileOfTheSameSize {
    taken: PathBuf,
    size: usize,
    done: Mutex<bool>,
}

impl Fs for PutsAFileOfTheSameSize {
    fn open_source(&self, path: &Path) -> io::Result<File> {
        let mut done = self.done.lock().unwrap();
        if !*done {
            *done = true;
            fs::create_dir_all(self.taken.parent().unwrap())?;
            fs::write(&self.taken, vec![b'x'; self.size])?;
        }
        drop(done);
        RealFs.open_source(path)
    }
}

/// A file as long as the copy, but with other bytes, that turns up at its
/// name is no copy of it: the copy goes next to it, and the file stays.
#[test]
fn a_file_of_the_same_size_at_the_name_is_no_duplicate() {
    let dir = TestDir::new();
    let card = card(&dir, &PAIR_AND_MORE[..1]);
    let destination = dir.path().join("out");
    let request = request(&card, &destination, "{name}{ext}");
    let fs_taken = PutsAFileOfTheSameSize {
        taken: destination.join("P1.JPG"),
        size: PAIR_AND_MORE[0].1,
        done: Mutex::new(false),
    };
    let mut db = database(&dir);
    let (id, outcome) = import(&fs_taken, &mut db, &request, &AtomicBool::new(false));
    assert!(outcome.is_clean(), "{outcome:?}");
    assert_eq!(outcome.duplicates, 0);
    assert_eq!(tree(&destination), ["P1-1.JPG", "P1.JPG"]);
    assert_eq!(
        fs::read(destination.join("P1.JPG")).unwrap(),
        vec![b'x'; PAIR_AND_MORE[0].1]
    );
    let files = db.files(id).unwrap();
    assert_eq!(files[0].target_path, "P1-1.JPG");
}

fn inode(path: &Path) -> u64 {
    fs::metadata(path).unwrap().ino()
}

/// A card for the tests of reading (D43): files that cannot be read while
/// it answers, and a file half way through which it is pulled out.
#[derive(Default)]
struct TestCard {
    /// The inodes of the files that cannot be read.
    bad: Vec<u64>,
    /// The inode of the file during whose read the card is pulled out.
    pulled_at: Option<u64>,
    pulled: AtomicBool,
    /// Checks of the device that still find the card once pulled out.
    found_after_pull: AtomicUsize,
    /// The file system has no reads past the caches.
    no_direct: bool,
    /// The system tells that the card is gone.
    system_tells: bool,
    /// What a read gives once the card is pulled out, EIO when none.
    pulled_error: Option<i32>,
}

impl TestCard {
    fn pulled_at(path: &Path) -> Self {
        Self {
            pulled_at: Some(inode(path)),
            ..Self::default()
        }
    }

    fn bad(paths: &[&PathBuf]) -> Self {
        Self {
            bad: paths.iter().map(|p| inode(p)).collect(),
            ..Self::default()
        }
    }
}

impl Fs for TestCard {
    fn read_source(&self, source: &mut File, buffer: &mut [u8]) -> io::Result<usize> {
        if self.pulled.load(Ordering::Relaxed) {
            return Err(errno(self.pulled_error.unwrap_or(libc::EIO)));
        }
        let read = source.metadata()?.ino();
        if Some(read) == self.pulled_at {
            // Half a buffer comes, then the card is gone.
            self.pulled.store(true, Ordering::Relaxed);
            let half = buffer.len() / 2;
            return source.read(&mut buffer[..half]);
        }
        if self.bad.contains(&read) {
            return Err(errno(libc::EIO));
        }
        source.read(buffer)
    }

    fn read_from_device(&self, path: &Path) -> io::Result<()> {
        if self.no_direct {
            return Err(errno(libc::EINVAL));
        }
        if self.pulled.load(Ordering::Relaxed) {
            let found = self.found_after_pull.load(Ordering::Relaxed);
            if found > 0 {
                self.found_after_pull.store(found - 1, Ordering::Relaxed);
                return Ok(());
            }
            return Err(errno(libc::EIO));
        }
        if self.bad.contains(&inode(path)) {
            return Err(errno(libc::EIO));
        }
        Ok(())
    }

    fn source_removed(&self) -> bool {
        self.system_tells && self.pulled.load(Ordering::Relaxed)
    }
}

/// Eight files of the card in `dir` through `test_card`, then whatever is
/// left resumed on the card as it is.
fn eight_through(dir: &TestDir, test_card: &dyn Fn(&Card) -> TestCard) -> (Outcome, Outcome) {
    let card = eight_files(dir);
    let destination = dir.path().join("out");
    let request = request(&card, &destination, "{name}{ext}");
    let mut db = database(dir);
    let (id, first) = import(
        &test_card(&card),
        &mut db,
        &request,
        &AtomicBool::new(false),
    );
    let unfinished = db
        .unfinished_import("card", Some("1234-ABCD"), "LUMIX", "")
        .unwrap();
    let then = match unfinished {
        Some(unfinished) => {
            assert_eq!(unfinished.id, id);
            let comparison = compare_with_source(&RealFs, &db, &unfinished, &card.root).unwrap();
            go_on(&db, &comparison, &card.root, Resume::Finish)
        }
        None => outcome_of(&db, id, &destination).unwrap(),
    };
    (first, then)
}

#[test]
fn a_card_pulled_out_half_way_through_a_file_fails_no_file() {
    let dir = TestDir::new();
    let (first, then) = eight_through(&dir, &|card| TestCard::pulled_at(&card.files[3].path));
    assert!(first.interrupted, "{first:?}");
    assert_eq!(
        (first.verified, first.errors, first.pending),
        (3, 0, 5),
        "{first:?}"
    );
    assert!(then.is_clean(), "{then:?}");
    assert_eq!(then.verified, 8);
}

#[test]
fn a_card_still_found_by_the_first_checks_fails_no_file() {
    let dir = TestDir::new();
    let (first, then) = eight_through(&dir, &|card| {
        let test_card = TestCard::pulled_at(&card.files[3].path);
        test_card.found_after_pull.store(2, Ordering::Relaxed);
        test_card
    });
    assert_eq!(
        (first.verified, first.errors, first.pending),
        (3, 0, 5),
        "{first:?}"
    );
    assert!(then.is_clean(), "{then:?}");
}

#[test]
fn the_system_telling_that_the_card_is_gone_is_enough() {
    let dir = TestDir::new();
    let (first, _) = eight_through(&dir, &|card| {
        let test_card = TestCard {
            system_tells: true,
            ..TestCard::pulled_at(&card.files[3].path)
        };
        test_card.found_after_pull.store(100, Ordering::Relaxed);
        test_card
    });
    assert_eq!((first.errors, first.pending), (0, 5), "{first:?}");
}

/// An iPhone unplugged or locked half way through a file (D102): its files
/// are read through gvfs-fuse, which has no reads past the caches and gives
/// ENOTCONN once gvfs lost the phone, EIO while it cannot read it. The file
/// waits, as for a card pulled out, and the rest is finished later.
#[test]
fn an_iphone_unplugged_half_way_leaves_the_rest_to_finish() {
    for error in [libc::ENOTCONN, libc::EIO] {
        let dir = TestDir::new();
        let (first, then) = eight_through(&dir, &|card| TestCard {
            no_direct: true,
            pulled_error: Some(error),
            ..TestCard::pulled_at(&card.files[3].path)
        });
        assert!(first.interrupted, "{error}: {first:?}");
        assert_eq!(
            (first.verified, first.errors, first.pending),
            (3, 0, 5),
            "{error}: {first:?}"
        );
        assert!(then.is_clean(), "{error}: {then:?}");
        assert_eq!(then.verified, 8);
    }
}

#[test]
fn an_unreadable_file_on_a_card_that_answers_is_one_error() {
    let dir = TestDir::new();
    let (first, _) = eight_through(&dir, &|card| TestCard::bad(&[&card.files[3].path]));
    assert_eq!(
        (first.verified, first.errors, first.pending),
        (7, 1, 0),
        "{first:?}"
    );
}

#[test]
fn three_unreadable_files_in_a_row_stop_the_import() {
    let dir = TestDir::new();
    let (first, _) = eight_through(&dir, &|card| {
        TestCard::bad(&[
            &card.files[2].path,
            &card.files[3].path,
            &card.files[4].path,
        ])
    });
    assert!(first.interrupted, "{first:?}");
    assert_eq!(
        (first.verified, first.errors, first.pending),
        (2, 2, 4),
        "{first:?}"
    );
}

#[test]
fn unreadable_files_with_a_good_one_among_them_do_not_stop_the_import() {
    let dir = TestDir::new();
    let (first, _) = eight_through(&dir, &|card| {
        TestCard::bad(&[
            &card.files[1].path,
            &card.files[2].path,
            &card.files[4].path,
            &card.files[5].path,
        ])
    });
    assert_eq!(
        (first.verified, first.errors, first.pending),
        (4, 4, 0),
        "{first:?}"
    );
}

#[test]
fn without_reads_past_the_caches_a_plain_read_tells_the_card() {
    let dir = TestDir::new();
    let (bad, _) = eight_through(&dir, &|card| TestCard {
        no_direct: true,
        ..TestCard::bad(&[&card.files[3].path])
    });
    assert_eq!((bad.verified, bad.errors), (7, 1), "{bad:?}");
    let dir = TestDir::new();
    let (pulled, _) = eight_through(&dir, &|card| TestCard {
        no_direct: true,
        ..TestCard::pulled_at(&card.files[3].path)
    });
    assert_eq!((pulled.errors, pulled.pending), (0, 5), "{pulled:?}");
}

#[test]
fn a_photo_gets_a_sidecar_with_its_session_and_a_video_none() {
    let dir = TestDir::new();
    let card = card(&dir, &PAIR_AND_MORE);
    let before = manifest(&card.root);
    let destination = dir.path().join("out");
    let mut request = request(&card, &destination, "{name}{ext}");
    request.template = Some(Template {
        author: "Anna".to_owned(),
        description: "Sesja {session}".to_owned(),
        ..Template::default()
    });
    let mut db = database(&dir);
    let stop = AtomicBool::new(false);
    let (_, outcome) = import(&RealFs, &mut db, &request, &stop);
    assert!(outcome.is_clean(), "{outcome:?}");
    assert_eq!(
        tree(&destination),
        [
            "P1.JPG",
            "P1.JPG.xmp",
            "P1.RW2",
            "P1.RW2.xmp",
            "P2.JPG",
            "P2.JPG.xmp",
            "P3.MP4",
        ]
    );
    let text = fs::read_to_string(destination.join("P2.JPG.xmp")).unwrap();
    assert!(text.contains("Sesja Hel") && text.contains("Anna"));
    // Before the read below, which has a time of access of its own.
    assert_eq!(manifest(&card.root), before);
    // The copies are the bytes of the card, the sidecars are beside them.
    assert_eq!(
        fs::read(destination.join("P2.JPG")).unwrap(),
        fs::read(&card.files[2].path).unwrap()
    );

    // Importing again writes nothing, sidecars included.
    let folders = folder_times(&destination);
    let (_, again) = import(&RealFs, &mut db, &request, &stop);
    assert_eq!(again.duplicates, 4);
    assert_eq!(folder_times(&destination), folders);
}

#[test]
fn a_sidecar_that_cannot_be_written_leaves_the_file_to_a_resume() {
    struct NoSidecar;
    impl Fs for NoSidecar {
        fn rename_no_replace(&self, from: &Path, to: &Path) -> io::Result<()> {
            if to.extension().is_some_and(|e| e == "xmp") {
                return Err(errno(libc::EIO));
            }
            RealFs.rename_no_replace(from, to)
        }
    }
    let dir = TestDir::new();
    let card = card(&dir, &[("P1.JPG", 1000)]);
    let destination = dir.path().join("out");
    let mut request = request(&card, &destination, "{name}{ext}");
    request.template = Some(Template {
        author: "Anna".to_owned(),
        ..Template::default()
    });
    let mut db = database(&dir);
    let (id, outcome) = import(&NoSidecar, &mut db, &request, &AtomicBool::new(false));
    assert_eq!((outcome.verified, outcome.pending), (0, 1));
    assert!(outcome.interrupted && !outcome.is_clean());
    let issue = db.files(id).unwrap()[0].error.clone().unwrap();
    assert!(issue.starts_with("sidecar: "), "{issue}");
    assert_eq!(tree(&destination), ["P1.JPG"]);

    let unfinished = db
        .unfinished_import("card", Some("1234-ABCD"), "LUMIX", "")
        .unwrap()
        .unwrap();
    let comparison = compare_with_source(&RealFs, &db, &unfinished, &card.root).unwrap();
    let resumed = go_on(&db, &comparison, &card.root, Resume::Finish);
    assert!(resumed.is_clean(), "{resumed:?}");
    assert_eq!(resumed.duplicates, 0);
    assert_eq!(tree(&destination), ["P1.JPG", "P1.JPG.xmp"]);
    assert_eq!(db.files(id).unwrap()[0].error, None);
}

/// Where a run is cut off, as by a crash or a power cut.
#[derive(Clone, Copy, Debug)]
enum Cut {
    /// The copy has its name, its sidecar is not begun.
    CopyNamed,
    /// The sidecar is written under its hidden name.
    SidecarWritten,
    /// The sidecar has its name, the file is not noted as done.
    SidecarNamed,
}

struct CutsOff {
    at: Cut,
    sidecar: PathBuf,
}

impl Fs for CutsOff {
    fn sync_named(&self, file: &File) -> io::Result<()> {
        assert!(!matches!(self.at, Cut::CopyNamed), "cut off");
        file.sync_all()
    }

    fn rename_no_replace(&self, from: &Path, to: &Path) -> io::Result<()> {
        assert!(
            !(matches!(self.at, Cut::SidecarWritten) && to == self.sidecar),
            "cut off"
        );
        RealFs.rename_no_replace(from, to)
    }

    fn sync_folder(&self, folder: &File) -> io::Result<()> {
        assert!(
            !(matches!(self.at, Cut::SidecarNamed) && self.sidecar.exists()),
            "cut off"
        );
        folder.sync_all()
    }
}

/// An import of one photo with a template, cut off at `at`, compared with
/// the card for a resume.
fn cut_off(
    dir: &TestDir,
    db: &mut Database,
    card: &Card,
    at: Cut,
    sidecar: &str,
) -> (PathBuf, Comparison) {
    let destination = dir.path().join("out");
    let mut request = request(card, &destination, "{name}{ext}");
    request.template = Some(Template {
        author: "Anna".to_owned(),
        description: "Sesja {session}".to_owned(),
        ..Template::default()
    });
    let fs = CutsOff {
        at,
        sidecar: destination.join(sidecar),
    };
    let stop = AtomicBool::new(false);
    let run = panic::catch_unwind(AssertUnwindSafe(|| import(&fs, db, &request, &stop)));
    assert!(run.is_err(), "{at:?}: the run was not cut off");
    let unfinished = db
        .unfinished_import("card", Some("1234-ABCD"), "LUMIX", "")
        .unwrap()
        .unwrap();
    assert_ne!(
        db.files(unfinished.id).unwrap()[0].state,
        FileState::Verified,
        "{at:?}"
    );
    let comparison = compare_with_source(&RealFs, db, &unfinished, &card.root).unwrap();
    (destination, comparison)
}

#[test]
fn a_crash_around_the_sidecar_is_finished_by_a_resume() {
    for at in [Cut::CopyNamed, Cut::SidecarWritten, Cut::SidecarNamed] {
        let dir = TestDir::new();
        let card = card(&dir, &[("P1.JPG", 1000)]);
        let mut db = database(&dir);
        let (destination, comparison) = cut_off(&dir, &mut db, &card, at, "P1.JPG.xmp");
        assert_eq!(comparison.left, 1, "{at:?}");

        let outcome = go_on(&db, &comparison, &card.root, Resume::Finish);
        assert_eq!(tree(&destination), ["P1.JPG", "P1.JPG.xmp"], "{at:?}");
        assert!(outcome.is_clean(), "{at:?}: {outcome:?}");
        assert_eq!(outcome.duplicates, 0, "{at:?}: its own copy");
        let text = fs::read_to_string(destination.join("P1.JPG.xmp")).unwrap();
        assert!(
            text.contains("Anna") && text.contains("Sesja Hel"),
            "{at:?}"
        );
        assert_eq!(
            db.files(comparison.import).unwrap()[0].state,
            FileState::Verified
        );
    }
}

#[test]
fn a_resume_leaves_a_sidecar_that_appeared_after_the_crash() {
    let dir = TestDir::new();
    let card = card(&dir, &[("P1.JPG", 1000)]);
    let mut db = database(&dir);
    let (destination, comparison) = cut_off(&dir, &mut db, &card, Cut::CopyNamed, "P1.JPG.xmp");
    fs::write(destination.join("P1.JPG.xmp"), b"from Kadr").unwrap();
    let outcome = go_on(&db, &comparison, &card.root, Resume::Finish);
    assert!(outcome.is_clean(), "{outcome:?}");
    assert_eq!(
        fs::read(destination.join("P1.JPG.xmp")).unwrap(),
        b"from Kadr"
    );
}

#[test]
fn a_crash_after_a_copy_took_another_name_finds_it_there() {
    let dir = TestDir::new();
    let card = card(&dir, &[("P1.JPG", 1000)]);
    let destination = dir.path().join("out");
    let other = vec![9; 1000];
    fs::create_dir_all(&destination).unwrap();
    fs::write(destination.join("P1.JPG"), &other).unwrap();
    let mut db = database(&dir);
    let (_, comparison) = cut_off(&dir, &mut db, &card, Cut::CopyNamed, "unused");
    let outcome = go_on(&db, &comparison, &card.root, Resume::Finish);
    assert!(outcome.is_clean(), "{outcome:?}");
    assert_eq!(outcome.duplicates, 0);
    assert_eq!(
        tree(&destination),
        ["P1-1.JPG", "P1-1.JPG.xmp", "P1.JPG"],
        "one copy, under the name it took"
    );
    assert_eq!(fs::read(destination.join("P1.JPG")).unwrap(), other);
}

#[test]
fn a_resumed_import_keeps_its_template() {
    let dir = TestDir::new();
    let card = eight_files(&dir);
    let destination = dir.path().join("out");
    let mut request = request(&card, &destination, "{name}{ext}");
    request.template = Some(Template {
        author: "Anna".to_owned(),
        ..Template::default()
    });
    let stop = AtomicBool::new(false);
    let mut db = database(&dir);
    let (_, first) = import(&StopsAfterFirst(&stop), &mut db, &request, &stop);
    assert!(first.interrupted);
    let unfinished = db
        .unfinished_import("card", Some("1234-ABCD"), "LUMIX", "")
        .unwrap()
        .unwrap();
    let comparison = compare_with_source(&RealFs, &db, &unfinished, &card.root).unwrap();
    let outcome = go_on(&db, &comparison, &card.root, Resume::Finish);
    assert!(outcome.is_clean(), "{outcome:?}");
    let sidecars = tree(&destination)
        .iter()
        .filter(|n| n.ends_with(".xmp"))
        .count();
    assert_eq!(sidecars, 8);
}

#[test]
fn a_run_tells_how_each_file_goes() {
    let dir = TestDir::new();
    let card = card(&dir, &[("P0.JPG", 0), ("P1.JPG", 1000), ("P2.JPG", 2000)]);
    let destination = dir.path().join("out");
    let request = request(&card, &destination, "{name}{ext}");
    let mut db = database(&dir);
    let checked = check(&RealFs, &request).unwrap();
    let id = plan(&mut db, &request, &checked, 1).unwrap();
    let events = Mutex::new(Vec::new());
    run(
        &RealFs,
        &db,
        id,
        &request.source.path,
        &destination,
        64 * 1024,
        &AtomicBool::new(false),
        &|event| events.lock().unwrap().push(event),
    )
    .unwrap();
    let events = events.into_inner().unwrap();
    assert!(matches!(&events[0], Event::Started { files } if files.len() == 3));
    assert!(matches!(&events[1], Event::Error));
    let files = db.files(id).unwrap();
    assert_eq!(files[0].error.as_deref(), Some(ISSUE_EMPTY));
    for position in [1, 2] {
        assert!(
            events
                .iter()
                .any(|e| matches!(e, Event::Done { position: p, .. } if *p == position))
        );
        assert!(!files[position as usize].duplicate);
    }
    assert!(matches!(events.last(), Some(Event::Bytes(3000))));
}

#[test]
fn only_a_whole_import_notes_its_speed() {
    let dir = TestDir::new();
    let names: Vec<(String, usize)> = (0..8).map(|i| (format!("P{i}.JPG"), 200_000)).collect();
    let files: Vec<(&str, usize)> = names.iter().map(|(n, s)| (n.as_str(), *s)).collect();
    let card = card(&dir, &files);
    let whole = request(&card, &dir.path().join("whole"), "{name}{ext}");
    let mut db = database(&dir);
    let (id, _) = import(&RealFs, &mut db, &whole, &AtomicBool::new(false));
    assert_eq!(
        db.import_speed(id).unwrap().map(|(bytes, _)| bytes),
        Some(1_600_000)
    );
    // Stopped half way.
    let stopped = request(&card, &dir.path().join("stopped"), "{name}{ext}");
    let stop = AtomicBool::new(false);
    let (id, outcome) = import(&StopsAfterFirst(&stop), &mut db, &stopped, &stop);
    assert!(outcome.interrupted, "{outcome:?}");
    assert_eq!(db.import_speed(id).unwrap(), None);
}

#[test]
fn a_card_pulled_half_way_leaves_the_rest_to_resume() {
    let dir = TestDir::new();
    let card = card(&dir, &PAIR_AND_MORE);
    let destination = dir.path().join("out");
    let request = request(&card, &destination, "{name}{ext}");
    let fs_gone = TestCard::pulled_at(&card.files[2].path);
    let mut db = database(&dir);
    let (id, outcome) = import(&fs_gone, &mut db, &request, &AtomicBool::new(false));
    assert!(outcome.interrupted);
    assert_eq!(
        (outcome.verified, outcome.errors, outcome.pending),
        (2, 0, 2)
    );
    assert_eq!(db.import_state(id).unwrap(), Some(ImportState::Interrupted));
    assert_eq!(tree(&destination), ["P1.JPG", "P1.RW2"]);
}

#[test]
fn a_bad_file_on_a_card_still_there_is_an_error_and_the_rest_go_on() {
    let dir = TestDir::new();
    let card = card(&dir, &PAIR_AND_MORE);
    let destination = dir.path().join("out");
    let request = request(&card, &destination, "{name}{ext}");
    let fs_bad = TestCard::bad(&[&card.files[2].path]);
    let mut db = database(&dir);
    let (id, outcome) = import(&fs_bad, &mut db, &request, &AtomicBool::new(false));
    // It stays open for the file to be tried again (D43).
    assert!(outcome.interrupted);
    assert_eq!(outcome.to_try_again, 1);
    assert_eq!(
        (outcome.verified, outcome.errors, outcome.pending),
        (3, 1, 0)
    );
    assert!(!outcome.is_clean());
    let error = db.files(id).unwrap()[2].error.clone().unwrap();
    assert!(error.starts_with("source: "), "{error}");
    assert_eq!(tree(&destination), ["P1.JPG", "P1.RW2", "P3.MP4"]);
}

/// The disk fills up at the write number `at`.
struct FillsUp {
    at: u32,
    writes: Mutex<u32>,
}

impl Fs for FillsUp {
    fn write_part(&self, part: &mut File, data: &[u8]) -> io::Result<()> {
        let mut writes = self.writes.lock().unwrap();
        *writes += 1;
        if *writes >= self.at {
            return Err(errno(libc::ENOSPC));
        }
        part.write_all(data)
    }
}

#[test]
fn a_full_disk_stops_the_import_and_leaves_no_part() {
    let dir = TestDir::new();
    let card = card(
        &dir,
        &[("P1.JPG", 1000), ("P2.JPG", 1000), ("P3.JPG", 1000)],
    );
    let destination = dir.path().join("out");
    let request = request(&card, &destination, "{name}{ext}");
    let fs_full = FillsUp {
        at: 2,
        writes: Mutex::new(0),
    };
    let mut db = database(&dir);
    let (id, outcome) = import(&fs_full, &mut db, &request, &AtomicBool::new(false));
    // The file at which it filled up waits with the rest, said once.
    assert!(
        outcome.interrupted && outcome.stopped == Some(Stop::NoSpace),
        "{outcome:?}"
    );
    assert_eq!(
        (outcome.verified, outcome.errors, outcome.pending),
        (1, 0, 2),
        "{outcome:?}"
    );
    assert_eq!(db.files(id).unwrap()[1].error, None);
    assert_eq!(tree(&destination), ["P1.JPG"]);
    // With space again "Finish the Import" copies them all.
    let unfinished = db
        .unfinished_import("card", Some("1234-ABCD"), "LUMIX", "")
        .unwrap()
        .unwrap();
    let comparison = compare_with_source(&RealFs, &db, &unfinished, &card.root).unwrap();
    let then = go_on(&db, &comparison, &card.root, Resume::Finish);
    assert!(then.is_clean(), "{then:?}");
    for (file, record) in card.files.iter().zip(db.files(id).unwrap()) {
        let copy = destination.join(&record.target_path);
        assert_eq!(fs::read(copy).unwrap(), fs::read(&file.path).unwrap());
    }
}

/// Changes a byte of everything written for the file of this size.
struct AlwaysFlips(usize);

impl Fs for AlwaysFlips {
    fn write_part(&self, part: &mut File, data: &[u8]) -> io::Result<()> {
        if data.len() == self.0 {
            let mut bad = data.to_vec();
            bad[0] ^= 1;
            return part.write_all(&bad);
        }
        part.write_all(data)
    }
}

#[test]
fn a_file_that_never_matches_is_an_error_and_the_rest_go_on() {
    let dir = TestDir::new();
    let card = card(
        &dir,
        &[("P1.JPG", 1000), ("P2.JPG", 2000), ("P3.JPG", 3000)],
    );
    let destination = dir.path().join("out");
    let request = request(&card, &destination, "{name}{ext}");
    let mut db = database(&dir);
    let (id, outcome) = import(
        &AlwaysFlips(2000),
        &mut db,
        &request,
        &AtomicBool::new(false),
    );
    assert_eq!((outcome.verified, outcome.errors), (2, 1));
    assert_eq!(db.files(id).unwrap()[1].error.as_deref(), Some("mismatch"));
    assert_eq!(tree(&destination), ["P1.JPG", "P3.JPG"]);
}

/// Asks to stop once a file has its name.
struct StopsAfterFirst<'a>(&'a AtomicBool);

impl Fs for StopsAfterFirst<'_> {
    fn sync_named(&self, file: &File) -> io::Result<()> {
        self.0.store(true, Ordering::Relaxed);
        file.sync_all()
    }
}

#[test]
fn stopping_finishes_the_files_under_way_and_leaves_the_rest() {
    let dir = TestDir::new();
    let names: Vec<(String, usize)> = (0..8).map(|i| (format!("P{i}.JPG"), 200_000)).collect();
    let files: Vec<(&str, usize)> = names.iter().map(|(n, s)| (n.as_str(), *s)).collect();
    let card = card(&dir, &files);
    let destination = dir.path().join("out");
    let request = request(&card, &destination, "{name}{ext}");
    let stop = AtomicBool::new(false);
    let mut db = database(&dir);
    let (id, outcome) = import(&StopsAfterFirst(&stop), &mut db, &request, &stop);
    assert!(outcome.interrupted);
    assert_eq!(outcome.errors, 0);
    assert!(
        outcome.verified >= 1 && outcome.verified <= 1 + QUEUE + 1,
        "{outcome:?}"
    );
    assert_eq!(outcome.verified + outcome.pending, 8);
    assert_eq!(db.import_state(id).unwrap(), Some(ImportState::Interrupted));
    // What was started is whole, and no `.part` is left.
    assert_eq!(tree(&destination).len(), outcome.verified);
    assert!(tree(&destination).iter().all(|n| n.ends_with(".JPG")));
}

#[test]
fn the_check_at_the_end_finds_a_copy_that_is_gone_or_cut() {
    let dir = TestDir::new();
    let card = card(
        &dir,
        &[("P1.JPG", 1000), ("P2.JPG", 1000), ("P3.JPG", 1000)],
    );
    let destination = dir.path().join("out");
    let request = request(&card, &destination, "{name}{ext}");
    let mut db = database(&dir);
    let (id, outcome) = import(&RealFs, &mut db, &request, &AtomicBool::new(false));
    assert!(outcome.is_clean());
    fs::remove_file(destination.join("P1.JPG")).unwrap();
    File::options()
        .write(true)
        .open(destination.join("P3.JPG"))
        .unwrap()
        .set_len(10)
        .unwrap();
    let after = outcome_of(&db, id, &destination).unwrap();
    assert_eq!(after.missing, ["P1.JPG", "P3.JPG"]);
    assert!(!after.is_clean());
}

/// Where the import writes, a link at the name of a copy is no file of it,
/// even to the same content: the copy goes under the next name, and the
/// link and what it points to stay as they were.
#[test]
fn a_link_at_the_name_of_a_copy_is_passed_by() {
    let dir = TestDir::new();
    let card = card(&dir, &PAIR_AND_MORE);
    let destination = dir.path().join("out");
    fs::create_dir_all(&destination).unwrap();
    let elsewhere = dir.path().join("elsewhere.JPG");
    fs::copy(&card.files[2].path, &elsewhere).unwrap();
    std::os::unix::fs::symlink(&elsewhere, destination.join("P2.JPG")).unwrap();
    let before = fs::read(&elsewhere).unwrap();
    let request = request(&card, &destination, "{name}{ext}");
    let mut db = database(&dir);
    let (id, outcome) = import(&RealFs, &mut db, &request, &AtomicBool::new(false));
    assert!(outcome.is_clean(), "{outcome:?}");
    assert_eq!(outcome.duplicates, 0, "{outcome:?}");
    let link = destination.join("P2.JPG");
    assert_eq!(fs::read_link(link).unwrap(), elsewhere);
    assert_eq!(fs::read(&elsewhere).unwrap(), before);
    assert_eq!(fs::read(destination.join("P2-1.JPG")).unwrap(), before);
    let summary = outcome_of(&db, id, &destination).unwrap();
    assert!(summary.missing.is_empty(), "{summary:?}");
}

/// Where the summary only counts, a link in the place of a copy to a file
/// of its size is the copy, and one to a file of another size is not.
#[test]
fn the_summary_follows_a_link_in_the_place_of_a_copy() {
    let dir = TestDir::new();
    let card = card(&dir, &PAIR_AND_MORE);
    let destination = dir.path().join("out");
    let request = request(&card, &destination, "{name}{ext}");
    let mut db = database(&dir);
    let (id, outcome) = import(&RealFs, &mut db, &request, &AtomicBool::new(false));
    assert!(outcome.is_clean(), "{outcome:?}");
    let moved = dir.path().join("moved.JPG");
    fs::rename(destination.join("P2.JPG"), &moved).unwrap();
    std::os::unix::fs::symlink(&moved, destination.join("P2.JPG")).unwrap();
    let summary = outcome_of(&db, id, &destination).unwrap();
    assert!(summary.missing.is_empty(), "{summary:?}");
    let short = dir.path().join("short.JPG");
    fs::write(&short, b"short").unwrap();
    fs::remove_file(destination.join("P2.JPG")).unwrap();
    std::os::unix::fs::symlink(&short, destination.join("P2.JPG")).unwrap();
    let summary = outcome_of(&db, id, &destination).unwrap();
    assert_eq!(summary.missing, ["P2.JPG"]);
    // Imported again, the link is passed by, and the rest are copies already.
    let (_, again) = import(&RealFs, &mut db, &request, &AtomicBool::new(false));
    assert_eq!(again.duplicates, 3, "{again:?}");
    assert_eq!(fs::read_link(destination.join("P2.JPG")).unwrap(), short);
    assert_eq!(
        fs::read(destination.join("P2-1.JPG")).unwrap(),
        fs::read(&moved).unwrap()
    );
}

#[test]
fn a_time_the_disk_did_not_keep_is_a_warning() {
    struct DropsTheTime;
    impl Fs for DropsTheTime {
        fn set_time(&self, _: &File, _: i64) -> io::Result<()> {
            Ok(())
        }
    }
    let dir = TestDir::new();
    let card = card(&dir, &[("P1.JPG", 1000)]);
    let destination = dir.path().join("out");
    let request = request(&card, &destination, "{name}{ext}");
    let mut db = database(&dir);
    let (id, outcome) = import(&DropsTheTime, &mut db, &request, &AtomicBool::new(false));
    assert_eq!((outcome.verified, outcome.warnings), (1, 1));
    assert!(!outcome.is_clean());
    assert_eq!(db.files(id).unwrap()[0].error.as_deref(), Some(ISSUE_TIME));
}

/// An import stopped after its first file, with the rest left.
fn stopped_import(dir: &TestDir, db: &mut Database, card: &Card) -> (Request, Unfinished) {
    let destination = dir.path().join("out");
    let request = request(card, &destination, "{counter}{ext}");
    let stop = AtomicBool::new(false);
    let (id, outcome) = import(&StopsAfterFirst(&stop), db, &request, &stop);
    assert!(outcome.interrupted, "{outcome:?}");
    let unfinished = db
        .unfinished_import("card", Some("1234-ABCD"), "LUMIX", "")
        .unwrap()
        .unwrap();
    assert_eq!(unfinished.id, id);
    (request, unfinished)
}

fn eight_files(dir: &TestDir) -> Card {
    let names: Vec<(String, usize)> = (0..8).map(|i| (format!("P{i}.JPG"), 200_000)).collect();
    let files: Vec<(&str, usize)> = names.iter().map(|(n, s)| (n.as_str(), *s)).collect();
    card(dir, &files)
}

/// Goes on as the window does, on this thread.
fn go_on(db: &Database, comparison: &Comparison, root: &Path, how: Resume) -> Outcome {
    apply_comparison(db, comparison).unwrap();
    match how {
        Resume::Finish => run(
            &RealFs,
            db,
            comparison.import,
            root,
            &comparison.destination,
            64 * 1024,
            &AtomicBool::new(false),
            &|_| {},
        )
        .unwrap(),
        Resume::End => end_import(db, comparison.import, &comparison.destination).unwrap(),
    }
}

#[test]
fn a_time_moved_by_a_time_zone_is_the_same_time() {
    let hour = 3600 * 1_000_000_000_i64;
    let t = BASE_TIME;
    assert!(same_time(t, t));
    assert!(same_time(t, t + 2 * hour));
    assert!(same_time(t, t - 14 * hour));
    assert!(same_time(t, t + 5 * hour + hour / 4 * 3));
    // Not whole quarters of an hour, or too far.
    assert!(!same_time(t, t + 7 * 60 * 1_000_000_000));
    assert!(!same_time(t, t + 1));
    assert!(!same_time(t, t + 15 * hour));
}

#[test]
fn an_unchanged_card_finishes_the_import() {
    let dir = TestDir::new();
    let card = eight_files(&dir);
    let mut db = database(&dir);
    let (request, unfinished) = stopped_import(&dir, &mut db, &card);
    let counter = db.next_number().unwrap();
    let comparison = compare_with_source(&RealFs, &db, &unfinished, &card.root).unwrap();
    assert!(comparison.changed.is_empty());
    assert_eq!(comparison.total, 8);
    assert!(comparison.left > 0 && comparison.left < 8);

    let outcome = go_on(&db, &comparison, &card.root, Resume::Finish);
    assert!(outcome.is_clean(), "{outcome:?}");
    assert_eq!(outcome.verified, 8);
    assert_eq!(
        db.import_state(unfinished.id).unwrap(),
        Some(ImportState::Finished)
    );
    assert_eq!(tree(&request.destination).len(), 8);
    for (file, record) in card.files.iter().zip(db.files(unfinished.id).unwrap()) {
        let copy = request.destination.join(&record.target_path);
        assert_eq!(fs::read(copy).unwrap(), fs::read(&file.path).unwrap());
    }
    // A resume takes no new numbers.
    assert_eq!(db.next_number().unwrap(), counter);
    // Only a run from start to end says how fast the card is.
    assert_eq!(db.import_speed(unfinished.id).unwrap(), None);
}

#[test]
fn a_card_with_other_files_finishes_those_unchanged_and_closes_the_gate() {
    let dir = TestDir::new();
    let card = eight_files(&dir);
    let mut db = database(&dir);
    let (request, unfinished) = stopped_import(&dir, &mut db, &card);
    let records = db.files(unfinished.id).unwrap();
    let done = records
        .iter()
        .position(|r| r.state == FileState::Verified)
        .unwrap();
    let copy = request.destination.join(&records[done].target_path);
    let old_copy = fs::read(&copy).unwrap();
    // One copied file changed on the card, one left is gone, one left has
    // another size.
    fs::write(&card.files[done].path, b"another photo").unwrap();
    fs::remove_file(&card.files[6].path).unwrap();
    fs::write(&card.files[7].path, b"shorter").unwrap();

    let comparison = compare_with_source(&RealFs, &db, &unfinished, &card.root).unwrap();
    assert_eq!(comparison.changed.len(), 3);
    let left_before = records
        .iter()
        .filter(|r| r.state == FileState::Pending)
        .count();
    assert_eq!(comparison.left, left_before - 2);

    let outcome = go_on(&db, &comparison, &card.root, Resume::Finish);
    assert!(!outcome.is_clean(), "the deletion gate stays closed");
    assert_eq!(outcome.source_changed, 3);
    assert_eq!(outcome.errors, 2);
    assert_eq!(outcome.pending, 0);
    // The copy of the old content stays, as it may be the only one.
    assert_eq!(fs::read(&copy).unwrap(), old_copy);
    let after = db.files(unfinished.id).unwrap();
    assert_eq!(after[done].state, FileState::Verified);
    assert!(after[done].source_changed);
    assert_eq!(after[6].error.as_deref(), Some(ISSUE_CHANGED));
    assert_eq!(after[7].state, FileState::Error);
}

/// A destination that refuses each write: with `errno`, or, with `None`,
/// in turn with EACCES and EIO.
struct Refuses {
    errno: Option<i32>,
    writes: AtomicUsize,
}

impl Refuses {
    fn with(errno: Option<i32>) -> Self {
        Self {
            errno,
            writes: AtomicUsize::new(0),
        }
    }
}

impl Fs for Refuses {
    fn write_part(&self, _: &mut File, _: &[u8]) -> io::Result<()> {
        let n = self.writes.fetch_add(1, Ordering::Relaxed);
        let alternate = if n.is_multiple_of(2) {
            libc::EACCES
        } else {
            libc::EIO
        };
        Err(errno(self.errno.unwrap_or(alternate)))
    }
}

/// The files of `card` imported through `fs` into `out`, then finished
/// with a destination that takes them.
fn refused_then_finished(dir: &TestDir, card: &Card, fs: &Refuses) -> (Outcome, Outcome) {
    let destination = dir.path().join("out");
    let request = request(card, &destination, "{name}{ext}");
    let mut db = database(dir);
    let (id, first) = import(fs, &mut db, &request, &AtomicBool::new(false));
    let then = match db
        .unfinished_import("card", Some("1234-ABCD"), "LUMIX", "")
        .unwrap()
    {
        Some(unfinished) => {
            assert_eq!(unfinished.id, id);
            let comparison = compare_with_source(&RealFs, &db, &unfinished, &card.root).unwrap();
            assert!(comparison.changed.is_empty(), "{comparison:?}");
            go_on(&db, &comparison, &card.root, Resume::Finish)
        }
        None => outcome_of(&db, id, &destination).unwrap(),
    };
    (first, then)
}

#[test]
fn three_files_the_destination_refuses_alike_stop_the_import_and_wait() {
    let dir = TestDir::new();
    let card = eight_files(&dir);
    let (first, then) = refused_then_finished(&dir, &card, &Refuses::with(Some(libc::EACCES)));
    assert!(first.interrupted, "{first:?}");
    let why = match &first.stopped {
        Some(Stop::Refused(why)) => why.as_str(),
        _ => "",
    };
    assert!(why.contains("os error 13"), "{first:?}");
    assert_eq!(
        (first.verified, first.errors, first.pending),
        (0, 0, 8),
        "{first:?}"
    );
    assert!(then.is_clean(), "{then:?}");
    assert_eq!(then.verified, 8);
}

/// A destination that refuses with `errno` the writes of the copies at the
/// positions it holds, in the order they are written, and takes the others.
struct RefusesAt {
    at: &'static [usize],
    errno: i32,
    parts: Mutex<Vec<String>>,
}

impl Fs for RefusesAt {
    fn write_part(&self, part: &mut File, bytes: &[u8]) -> io::Result<()> {
        use std::os::fd::AsRawFd;
        let path = fs::read_link(format!("/proc/self/fd/{}", part.as_raw_fd()))?;
        let path = path.to_string_lossy().into_owned();
        let mut parts = self.parts.lock().unwrap();
        let position = match parts.iter().position(|p| *p == path) {
            Some(position) => position,
            None => {
                parts.push(path);
                parts.len() - 1
            }
        };
        if self.at.contains(&position) {
            return Err(errno(self.errno));
        }
        RealFs.write_part(part, bytes)
    }
}

/// The eight files imported to a destination that refuses with `errno` the
/// copies at the positions `at`.
fn imported_refusing(at: &'static [usize], errno: i32) -> Outcome {
    let dir = TestDir::new();
    let card = eight_files(&dir);
    let request = request(&card, &dir.path().join("out"), "{name}{ext}");
    let mut db = database(&dir);
    let refuses = RefusesAt {
        at,
        errno,
        parts: Mutex::new(Vec::new()),
    };
    import(&refuses, &mut db, &request, &AtomicBool::new(false)).1
}

#[test]
fn two_files_refused_in_a_row_fail_alone() {
    let outcome = imported_refusing(&[2, 3], libc::EACCES);
    assert!(!outcome.interrupted, "{outcome:?}");
    assert_eq!(
        (outcome.verified, outcome.errors, outcome.pending),
        (6, 2, 0),
        "{outcome:?}"
    );
}

#[test]
fn a_third_file_refused_in_a_row_stops_the_import() {
    let outcome = imported_refusing(&[2, 3, 4], libc::EACCES);
    assert!(outcome.interrupted, "{outcome:?}");
    assert_eq!(
        (outcome.verified, outcome.errors, outcome.pending),
        (2, 0, 6),
        "{outcome:?}"
    );
}

#[test]
fn a_read_only_destination_stops_at_its_first_refusal() {
    // The later writes would go through: only the first refusal stops it.
    let outcome = imported_refusing(&[0], libc::EROFS);
    assert!(outcome.interrupted, "{outcome:?}");
    assert!(
        matches!(outcome.stopped, Some(Stop::Refused(_))),
        "{outcome:?}"
    );
    assert_eq!(outcome.errors, 0, "{outcome:?}");
}

#[test]
fn a_destination_read_only_stops_the_import_at_once() {
    let dir = TestDir::new();
    let card = eight_files(&dir);
    let refuses = Refuses::with(Some(libc::EROFS));
    let (first, then) = refused_then_finished(&dir, &card, &refuses);
    assert!(first.interrupted, "{first:?}");
    assert_eq!(
        (first.verified, first.errors, first.pending),
        (0, 0, 8),
        "{first:?}"
    );
    // The first and those read meanwhile, no more.
    assert!(refuses.writes.load(Ordering::Relaxed) <= 1 + QUEUE + 1);
    assert!(then.is_clean(), "{then:?}");
}

#[test]
fn errors_of_writing_that_differ_fail_their_files_alone() {
    let dir = TestDir::new();
    let card = eight_files(&dir);
    let (first, _) = refused_then_finished(&dir, &card, &Refuses::with(None));
    assert!(!first.interrupted, "{first:?}");
    assert_eq!(
        (first.verified, first.errors, first.pending),
        (0, 8, 0),
        "{first:?}"
    );
}

/// Takes the card away while the copy of the first file is read back: the
/// file was read whole, and the card is gone for the next.
#[derive(Default)]
struct PulledInReadBack {
    pulled: AtomicBool,
}

impl Fs for PulledInReadBack {
    fn read_source(&self, source: &mut File, buffer: &mut [u8]) -> io::Result<usize> {
        if self.pulled.load(Ordering::Relaxed) {
            return Err(errno(libc::EIO));
        }
        source.read(buffer)
    }

    fn read_back(&self, part: &File, buffer: &mut [u8], offset: u64) -> io::Result<usize> {
        use std::os::unix::fs::FileExt;
        self.pulled.store(true, Ordering::Relaxed);
        part.read_at(buffer, offset)
    }

    fn read_from_device(&self, _: &Path) -> io::Result<()> {
        if self.pulled.load(Ordering::Relaxed) {
            return Err(errno(libc::EIO));
        }
        Ok(())
    }
}

#[test]
fn a_card_pulled_out_while_a_copy_is_read_back_keeps_that_copy() {
    let dir = TestDir::new();
    let card = eight_files(&dir);
    let destination = dir.path().join("out");
    let request = request(&card, &destination, "{name}{ext}");
    let mut db = database(&dir);
    let (id, outcome) = import(
        &PulledInReadBack::default(),
        &mut db,
        &request,
        &AtomicBool::new(false),
    );
    assert!(outcome.card_gone() && outcome.interrupted, "{outcome:?}");
    assert_eq!(outcome.errors, 0, "{outcome:?}");
    let files = db.files(id).unwrap();
    assert_eq!(files[0].state, FileState::Verified, "{files:?}");
    assert!(outcome.pending > 0, "{outcome:?}");
    for (file, record) in card.files.iter().zip(&files) {
        if record.state == FileState::Verified {
            let copy = destination.join(&record.target_path);
            assert_eq!(fs::read(copy).unwrap(), fs::read(&file.path).unwrap());
        }
    }
}

/// Takes the card away, its folder and all, at the first read of a file.
struct PulledInComparison {
    root: PathBuf,
    pulled: AtomicBool,
}

impl Fs for PulledInComparison {
    fn read_source(&self, source: &mut File, buffer: &mut [u8]) -> io::Result<usize> {
        if !self.pulled.swap(true, Ordering::Relaxed) {
            fs::remove_dir_all(&self.root)?;
            return Err(errno(libc::EIO));
        }
        source.read(buffer)
    }
}

#[test]
fn a_card_pulled_out_while_an_import_is_compared_changes_nothing() {
    let dir = TestDir::new();
    let card = eight_files(&dir);
    let mut db = database(&dir);
    let (_, unfinished) = stopped_import(&dir, &mut db, &card);
    // A file whose `.part` was written, which the comparison reads again.
    let records = db.files(unfinished.id).unwrap();
    let pending = records
        .iter()
        .position(|r| r.state == FileState::Pending)
        .unwrap();
    let sum = copy::hex(&Sha1::digest(fs::read(&card.files[pending].path).unwrap()));
    db.mark_copied(records[pending].id, &sum).unwrap();
    let before = db.files(unfinished.id).unwrap();
    let pulling = PulledInComparison {
        root: card.root.clone(),
        pulled: AtomicBool::new(false),
    };
    let compared = compare_with_source(&pulling, &db, &unfinished, &card.root);
    assert!(
        matches!(compared, Err(CompareError::Absent)),
        "{compared:?}"
    );
    // Asked to try again with the card gone: the same.
    let again = compare_to_try_again(&RealFs, &db, &unfinished, &card.root);
    assert!(matches!(again, Err(CompareError::Absent)), "{again:?}");
    assert_eq!(db.files(unfinished.id).unwrap(), before);
}

/// A stopped import finished as before D72 with the card away during its
/// comparison: a file left to copy and a copy noted as changed, the card
/// as planned. The import, those two records, and the copy.
fn traces_of_a_card_pulled_out(
    dir: &TestDir,
    db: &mut Database,
    card: &Card,
) -> (i64, usize, usize) {
    let (_, unfinished) = stopped_import(dir, db, card);
    let records = db.files(unfinished.id).unwrap();
    let left = records
        .iter()
        .position(|r| r.state == FileState::Pending)
        .unwrap();
    let copied = records
        .iter()
        .position(|r| r.state == FileState::Verified)
        .unwrap();
    let mut comparison = compare_with_source(&RealFs, db, &unfinished, &card.root).unwrap();
    comparison.changed = vec![records[left].id, records[copied].id];
    let outcome = go_on(db, &comparison, &card.root, Resume::Finish);
    assert_eq!(outcome.source_changed, 2, "{outcome:?}");
    assert_eq!(
        db.import_state(unfinished.id).unwrap(),
        Some(ImportState::Finished)
    );
    (unfinished.id, left, copied)
}

#[test]
fn files_noted_as_changed_that_are_as_planned_come_back() {
    let dir = TestDir::new();
    let card = eight_files(&dir);
    let mut db = database(&dir);
    let (id, left, copied) = traces_of_a_card_pulled_out(&dir, &mut db, &card);
    assert_eq!(recheck_changed(&RealFs, &db, id, &card.root).unwrap(), 2);
    let files = db.files(id).unwrap();
    assert_eq!(
        (
            files[left].state,
            files[left].error.as_deref(),
            files[left].source_changed
        ),
        (FileState::Pending, None, false)
    );
    assert_eq!(
        (files[copied].state, files[copied].source_changed),
        (FileState::Verified, false)
    );
    // "Finish the Import" takes it.
    let unfinished = db
        .unfinished_import("card", Some("1234-ABCD"), "LUMIX", "")
        .unwrap()
        .unwrap();
    assert_eq!(unfinished.id, id);
    let comparison = compare_with_source(&RealFs, &db, &unfinished, &card.root).unwrap();
    let then = go_on(&db, &comparison, &card.root, Resume::Finish);
    assert!(then.is_clean(), "{then:?}");
    assert_eq!(then.verified, 8);
}

#[test]
fn files_noted_as_changed_that_changed_stay_so() {
    let dir = TestDir::new();
    let card = eight_files(&dir);
    let mut db = database(&dir);
    let (id, left, copied) = traces_of_a_card_pulled_out(&dir, &mut db, &card);
    // The one left is shorter; the copied one has other bytes, its size
    // and time as planned.
    fs::write(&card.files[left].path, b"shorter").unwrap();
    let path = &card.files[copied].path;
    let time = fs::metadata(path).unwrap().modified().unwrap();
    let mut bytes = fs::read(path).unwrap();
    bytes[0] ^= 1;
    fs::write(path, &bytes).unwrap();
    File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_times(FileTimes::new().set_modified(time))
        .unwrap();
    let before = db.files(id).unwrap();
    assert_eq!(recheck_changed(&RealFs, &db, id, &card.root).unwrap(), 0);
    assert_eq!(db.files(id).unwrap(), before);
    assert_eq!(db.import_state(id).unwrap(), Some(ImportState::Finished));
}

#[test]
fn a_card_pulled_out_while_changed_files_are_looked_at_changes_nothing() {
    let dir = TestDir::new();
    let card = eight_files(&dir);
    let mut db = database(&dir);
    let (id, _, _) = traces_of_a_card_pulled_out(&dir, &mut db, &card);
    let before = db.files(id).unwrap();
    // The copy is read whole and as planned, then the card is gone before
    // the file left is looked at.
    struct PulledAfterRead(PathBuf);
    impl Fs for PulledAfterRead {
        fn read_source(&self, source: &mut File, buffer: &mut [u8]) -> io::Result<usize> {
            let read = source.read(buffer)?;
            if read == 0 && self.0.exists() {
                fs::remove_dir_all(&self.0)?;
            }
            Ok(read)
        }
    }
    let rechecked = recheck_changed(&PulledAfterRead(card.root.clone()), &db, id, &card.root);
    assert!(
        matches!(rechecked, Err(CompareError::Absent)),
        "{rechecked:?}"
    );
    assert_eq!(db.files(id).unwrap(), before);
}

/// A card that does not answer, its folder still there, as one pulled
/// out while the system answers from its caches.
struct Silent;

impl Fs for Silent {
    fn read_from_device(&self, _: &Path) -> io::Result<()> {
        Err(errno(libc::EIO))
    }
}

#[test]
fn a_card_that_does_not_answer_while_it_is_compared_changes_nothing() {
    let dir = TestDir::new();
    let card = eight_files(&dir);
    let mut db = database(&dir);
    let (_, unfinished) = stopped_import(&dir, &mut db, &card);
    let before = db.files(unfinished.id).unwrap();
    // A file of the plan looks changed, but the card does not answer.
    fs::write(&card.files[7].path, b"x").unwrap();
    let compared = compare_with_source(&Silent, &db, &unfinished, &card.root);
    assert!(
        matches!(compared, Err(CompareError::Absent)),
        "{compared:?}"
    );
    assert_eq!(db.files(unfinished.id).unwrap(), before);
}

#[test]
fn a_card_that_does_not_answer_while_changed_files_are_looked_at_changes_nothing() {
    let dir = TestDir::new();
    let card = eight_files(&dir);
    let mut db = database(&dir);
    let (id, left, _) = traces_of_a_card_pulled_out(&dir, &mut db, &card);
    let before = db.files(id).unwrap();
    // The file noted as changed differs on the card, which does not answer.
    fs::write(&card.files[left].path, b"x").unwrap();
    let rechecked = recheck_changed(&Silent, &db, id, &card.root);
    assert!(
        matches!(rechecked, Err(CompareError::Absent)),
        "{rechecked:?}"
    );
    assert_eq!(db.files(id).unwrap(), before);
}

#[test]
fn ending_an_import_leaves_its_copies_and_says_what_was_not_copied() {
    let dir = TestDir::new();
    let card = eight_files(&dir);
    let mut db = database(&dir);
    let (request, unfinished) = stopped_import(&dir, &mut db, &card);
    let copies = tree(&request.destination);
    let counter = db.next_number().unwrap();
    let comparison = compare_with_source(&RealFs, &db, &unfinished, &card.root).unwrap();
    let outcome = go_on(&db, &comparison, &card.root, Resume::End);
    assert!(!outcome.is_clean());
    assert_eq!(outcome.pending, 0);
    assert_eq!(outcome.errors, comparison.left);
    // Told as left, and not tried again from the Log (D51).
    let left: Vec<FileRecord> = (db.files(unfinished.id).unwrap().into_iter())
        .filter(|f| f.state == FileState::Error)
        .collect();
    assert!(
        left.iter()
            .all(|f| f.error.as_deref() == Some(ISSUE_ABANDONED)),
        "{left:?}"
    );
    assert!(!left.iter().any(failed));
    let listed = db.imports().unwrap();
    let listed = listed.iter().find(|i| i.id == unfinished.id).unwrap();
    assert_eq!(listed.to_try_again, 0);
    assert_eq!(tree(&request.destination), copies);
    assert_eq!(db.next_number().unwrap(), counter);
    assert_eq!(
        db.import_state(unfinished.id).unwrap(),
        Some(ImportState::Finished)
    );
    assert!(
        db.unfinished_import("card", Some("1234-ABCD"), "LUMIX", "")
            .unwrap()
            .is_none()
    );
}

#[test]
fn a_part_with_another_sum_on_the_card_counts_as_changed() {
    let dir = TestDir::new();
    let card = eight_files(&dir);
    let mut db = database(&dir);
    let (request, unfinished) = stopped_import(&dir, &mut db, &card);
    let records = db.files(unfinished.id).unwrap();
    let pending = records
        .iter()
        .find(|r| r.state == FileState::Pending)
        .unwrap();
    // As if cut off right after its `.part`, and the same size and time
    // with other bytes on the card.
    db.mark_copied(pending.id, "0000").unwrap();
    let comparison = compare_with_source(&RealFs, &db, &unfinished, &card.root).unwrap();
    assert_eq!(comparison.changed, [pending.id]);

    // What a crash left of its `.part` goes.
    let folder = request.destination.join(
        Path::new(&pending.target_path)
            .parent()
            .unwrap_or(Path::new("")),
    );
    let stale = folder.join(part_name(unfinished.id, pending.position));
    fs::write(&stale, b"cut off").unwrap();
    let outcome = go_on(&db, &comparison, &card.root, Resume::Finish);
    assert_eq!(outcome.source_changed, 1);
    assert!(!stale.exists());
    assert!(
        tree(&request.destination)
            .iter()
            .all(|n| !n.contains(".part"))
    );
}

/// An import stopped after its first file is abandoned without its card
/// (D111): the two `.part` files of each file left go, and nothing else.
#[test]
fn an_import_abandoned_without_its_card_takes_only_its_own_parts_away() {
    let dir = TestDir::new();
    let card = eight_files(&dir);
    let mut db = database(&dir);
    let (request, unfinished) = stopped_import(&dir, &mut db, &card);
    fs::remove_dir_all(&card.root).unwrap();
    let id = unfinished.id;
    let records = db.files(id).unwrap();
    let left: Vec<_> = (records.iter())
        .filter(|r| r.state == FileState::Pending)
        .collect();
    let done = (records.iter())
        .find(|r| r.state == FileState::Verified)
        .unwrap();
    // Cut off right after its `.part` was written, and one with an error.
    db.mark_copied(left[0].id, "0000").unwrap();
    db.mark_error(left[1].id, ISSUE_TIME).unwrap();
    let [copied, failed, pending, link, folder] = [0, 1, 2, 3, 4].map(|i| left[i].position);
    let out = &request.destination;
    let copies = tree(out);
    let own = [
        part_name(id, copied),
        sidecar_part_name(id, copied),
        part_name(id, failed),
        part_name(id, pending),
        sidecar_part_name(id, pending),
    ];
    let others = [
        // Of another import, of a file already copied, and of no file.
        part_name(id + 1, pending),
        part_name(id * 10 + 1, pending),
        part_name(id, done.position),
        part_name(id, 999),
        // Of a rename, and of someone else.
        format!(".harvest-{id}-probe-1"),
        format!(".harvest-{id}-{pending}"),
        format!("harvest-{id}-{pending}.part"),
        "notes.part".to_owned(),
    ];
    for name in own.iter().chain(&others) {
        fs::write(out.join(name), name).unwrap();
    }
    std::os::unix::fs::symlink(out.join("notes.part"), out.join(part_name(id, link))).unwrap();
    fs::create_dir(out.join(part_name(id, folder))).unwrap();
    fs::write(out.join(part_name(id, folder)).join("kept"), b"kept").unwrap();
    let before = tree(out);

    abandon(&db, &unfinished).unwrap();

    let after = tree(out);
    let gone: Vec<_> = (before.iter())
        .filter(|name| !after.contains(name))
        .cloned()
        .collect();
    let mut expected = own.to_vec();
    expected.sort();
    assert_eq!(gone, expected);
    assert!(copies.iter().all(|copy| after.contains(copy)));
    assert!(out.join(part_name(id, link)).is_symlink());
    assert_eq!(fs::read(out.join("notes.part")).unwrap(), b"notes.part");

    let import = db.import_listing(id).unwrap().unwrap();
    assert_eq!(import.state, ImportState::Finished);
    // How long it took is not known.
    assert!(db.is_resumed(id).unwrap());
    let records = db.files(id).unwrap();
    let issue = |i: u64| records.iter().find(|r| r.position == i).unwrap();
    assert_eq!(issue(copied).error.as_deref(), Some(ISSUE_ABANDONED));
    assert_eq!(issue(pending).error.as_deref(), Some(ISSUE_ABANDONED));
    assert_eq!(issue(failed).error.as_deref(), Some(ISSUE_TIME));
    assert_eq!(issue(done.position).state, FileState::Verified);
}

/// Without its destination nothing of the import changes, so that it can be
/// abandoned once the disk is there; nor when a `.part` cannot be deleted.
#[test]
fn an_import_is_not_abandoned_without_its_destination() {
    use std::os::unix::fs::PermissionsExt;
    let dir = TestDir::new();
    let card = eight_files(&dir);
    let mut db = database(&dir);
    let (request, unfinished) = stopped_import(&dir, &mut db, &card);
    let id = unfinished.id;
    let left = (db.files(id).unwrap().into_iter())
        .find(|r| r.state == FileState::Pending)
        .unwrap();
    db.mark_copied(left.id, "0000").unwrap();
    let out = &request.destination;
    fs::write(out.join(part_name(id, left.position)), b"cut off").unwrap();
    let before = (db.files(id).unwrap(), tree(out));
    let same = |out: &Path| {
        assert_eq!((db.files(id).unwrap(), tree(out)), before);
        let state = db.import_listing(id).unwrap().unwrap().state;
        assert_eq!(state, ImportState::Interrupted);
    };

    let away = dir.path().join("away");
    fs::rename(out, &away).unwrap();
    let refused = abandon(&db, &unfinished);
    assert!(matches!(refused, Err(CannotAbandon::Destination(_))));
    same(&away);
    fs::rename(&away, out).unwrap();

    let mode = |mode| fs::set_permissions(out, fs::Permissions::from_mode(mode)).unwrap();
    mode(0o555);
    let refused = abandon(&db, &unfinished);
    mode(0o755);
    assert!(matches!(refused, Err(CannotAbandon::Destination(_))));
    same(out);

    abandon(&db, &unfinished).unwrap();
    assert!(tree(out).iter().all(|name| !name.contains(".part")));
}

/// The files under `root`, sorted, up to `limit` bytes.
fn files_to_measure(root: &Path, limit: u64) -> Vec<MediaFile> {
    let mut total = 0;
    let mut files = Vec::new();
    for name in tree(root) {
        let path = root.join(&name);
        let m = fs::metadata(&path).unwrap();
        if name.starts_with('.') || m.len() == 0 {
            continue;
        }
        if total + m.len() > limit && !files.is_empty() {
            break;
        }
        total += m.len();
        files.push(MediaFile {
            name: name.clone(),
            path,
            kind: Kind::Photo,
            size: m.len(),
            mtime_ns: i128::from(m.mtime()) * 1_000_000_000 + i128::from(m.mtime_nsec()),
            taken: None,
            camera: None,
            duration: None,
            key: None,
            on_disk: OnDisk::New,
        });
    }
    files
}

/// Drops the files from the page cache, without touching them.
fn evict(files: &[MediaFile]) {
    use std::os::fd::AsRawFd;
    for file in files {
        let handle = RealFs.open_source(&file.path).unwrap();
        #[expect(unsafe_code, reason = "posix_fadvise has no safe wrapper in std")]
        // SAFETY: a valid descriptor; the advice changes no data.
        unsafe {
            libc::posix_fadvise(handle.as_raw_fd(), 0, 0, libc::POSIX_FADV_DONTNEED);
        }
    }
}

/// A measurement for `build-aux/pomiar-kopiowania.sh`. With
/// `HARVEST_MEASURE=read` it only reads the source; with `copy` it runs the
/// job into `HARVEST_MEASURE_TARGET`. It prints one line `RESULT`.
#[test]
#[ignore = "a measurement: build-aux/pomiar-kopiowania.sh"]
fn measure() {
    let var = |name: &str| std::env::var(name).unwrap();
    let source = PathBuf::from(var("HARVEST_MEASURE_SOURCE"));
    let chunk: usize = var("HARVEST_MEASURE_CHUNK_MIB").parse::<usize>().unwrap() * 1024 * 1024;
    let limit: u64 = var("HARVEST_MEASURE_LIMIT").parse().unwrap();
    let files = files_to_measure(&source, limit);
    let bytes: u64 = files.iter().map(|f| f.size).sum();
    evict(&files);

    let started = Instant::now();
    if var("HARVEST_MEASURE") == "read" {
        let mut buffer = vec![0; chunk];
        for file in &files {
            let mut handle = RealFs.open_source(&file.path).unwrap();
            while handle.read(&mut buffer).unwrap() > 0 {}
        }
    } else {
        let target = PathBuf::from(var("HARVEST_MEASURE_TARGET"));
        let request = Request {
            source: SourceFacts {
                kind: "folder",
                label: "measure".to_owned(),
                uuid: None,
                path: source.clone(),
            },
            destination: target.join("copies"),
            pattern: "{name}{ext}".to_owned(),
            video_pattern: None,
            shots: files
                .iter()
                .map(|f| ShotRequest {
                    files: vec![f.clone()],
                    session: String::new(),
                })
                .collect(),
            digits: 4,
            photos: "Photos".to_owned(),
            videos: "Videos".to_owned(),
            template: None,
            upload: None,
        };
        let mut db = Database::open(&target.join("db/harvest.sqlite3")).unwrap();
        let checked = check(&RealFs, &request).unwrap();
        let id = plan(&mut db, &request, &checked, 1).unwrap();
        let outcome = run(
            &RealFs,
            &db,
            id,
            &source,
            &request.destination,
            chunk,
            &AtomicBool::new(false),
            &|_| {},
        )
        .unwrap();
        assert!(outcome.is_clean(), "{outcome:?}");
    }
    let seconds = started.elapsed().as_secs_f64();
    println!(
        "RESULT {} {bytes} {seconds:.3} {:.1}",
        files.len(),
        bytes as f64 / seconds / 1e6
    );
    assert_eq!(CHUNK, 4 * 1024 * 1024);
}

/// Goes on as the window does, reading through `fs`.
fn go_on_through<F: Fs>(fs: &F, db: &Database, comparison: &Comparison, root: &Path) -> Outcome {
    apply_comparison(db, comparison).unwrap();
    run(
        fs,
        db,
        comparison.import,
        root,
        &comparison.destination,
        64 * 1024,
        &AtomicBool::new(false),
        &|_| {},
    )
    .unwrap()
}

/// The state of a card pulled out after 26 of 310 files, while the check
/// of the card still found it for 47 of them: they failed to be read, and
/// the rest were left to copy.
#[test]
fn a_resume_tries_again_the_files_the_card_did_not_give() {
    let dir = TestDir::new();
    let names: Vec<(String, usize)> = (0..310).map(|i| (format!("P{i:04}.JPG"), 2000)).collect();
    let files: Vec<(&str, usize)> = names.iter().map(|(n, s)| (n.as_str(), *s)).collect();
    let card = card(&dir, &files);
    let destination = dir.path().join("out");
    let request = request(&card, &destination, "{name}{ext}");
    let mut db = database(&dir);
    let pulled = TestCard::pulled_at(&card.files[26].path);
    let (id, first) = import(&pulled, &mut db, &request, &AtomicBool::new(false));
    assert_eq!((first.verified, first.pending), (26, 284), "{first:?}");
    for record in &db.files(id).unwrap()[26..73] {
        db.mark_error(record.id, "source: Input/output error (os error 5)")
            .unwrap();
    }

    let unfinished = db
        .unfinished_import("card", Some("1234-ABCD"), "LUMIX", "")
        .unwrap()
        .unwrap();
    let comparison = compare_with_source(&RealFs, &db, &unfinished, &card.root).unwrap();
    let outcome = go_on(&db, &comparison, &card.root, Resume::Finish);
    assert!(outcome.is_clean(), "{outcome:?}");
    assert_eq!(outcome.verified, 310);
}

#[test]
fn a_file_unreadable_twice_ends_the_import_with_an_error() {
    let dir = TestDir::new();
    let card = eight_files(&dir);
    let destination = dir.path().join("out");
    let request = request(&card, &destination, "{name}{ext}");
    let mut db = database(&dir);
    let bad = TestCard::bad(&[&card.files[3].path]);
    let (id, first) = import(&bad, &mut db, &request, &AtomicBool::new(false));
    assert!(first.interrupted, "{first:?}");
    assert_eq!((first.errors, first.to_try_again), (1, 1));

    let unfinished = db
        .unfinished_import("card", Some("1234-ABCD"), "LUMIX", "")
        .unwrap()
        .expect("an import with a file to try again is offered");
    let comparison = compare_with_source(&RealFs, &db, &unfinished, &card.root).unwrap();
    assert_eq!(comparison.left, 1);
    let second = go_on_through(&bad, &db, &comparison, &card.root);
    assert!(!second.interrupted, "{second:?}");
    assert_eq!(
        (second.verified, second.errors, second.to_try_again),
        (7, 1, 0)
    );
    assert_eq!(db.import_state(id).unwrap(), Some(ImportState::Finished));
    let error = db.files(id).unwrap()[3].error.clone().unwrap();
    assert!(error.starts_with("unreadable: "), "{error}");
    assert!(
        db.unfinished_import("card", Some("1234-ABCD"), "LUMIX", "")
            .unwrap()
            .is_none(),
        "no offer to finish an import with only errors for good"
    );
}

/// The import `id` of `card` gone on with, on the card as it reads through
/// `test_card`.
fn finished_through(test_card: &TestCard, db: &Database, id: i64, card: &Card) -> Outcome {
    let unfinished = db.import_to_go_on(id).unwrap().unwrap();
    let comparison = compare_with_source(&RealFs, db, &unfinished, &card.root).unwrap();
    go_on_through(test_card, db, &comparison, &card.root)
}

/// Files that fail once more on a card that answers do not stop the import
/// (D43): those after them are copied.
#[test]
fn files_unreadable_again_do_not_stop_the_import() {
    let dir = TestDir::new();
    let card = eight_files(&dir);
    let request = request(&card, &dir.path().join("out"), "{name}{ext}");
    let mut db = database(&dir);
    let bad = TestCard::bad(&[
        &card.files[2].path,
        &card.files[3].path,
        &card.files[4].path,
        &card.files[5].path,
    ]);
    let (id, first) = import(&bad, &mut db, &request, &AtomicBool::new(false));
    assert_eq!((first.verified, first.errors, first.pending), (2, 2, 4));

    let second = finished_through(&bad, &db, id, &card);
    assert_eq!(
        (second.verified, second.errors, second.pending),
        (4, 4, 0),
        "{second:?}"
    );
    assert_eq!(second.to_try_again, 2, "the two that failed only once");
    let third = finished_through(&bad, &db, id, &card);
    assert!(!third.interrupted, "{third:?}");
    assert_eq!((third.verified, third.errors), (4, 4), "{third:?}");

    // Nor those of a finished import tried again from the Log (D51).
    let finished = db.import_to_go_on(id).unwrap().unwrap();
    let comparison = compare_to_try_again(&RealFs, &db, &finished, &card.root).unwrap();
    let again = go_on_through(&bad, &db, &comparison, &card.root);
    assert_eq!((again.errors, again.pending), (4, 0), "{again:?}");
}

/// An import of `card` that was interrupted, with the files at `failed`
/// not read then.
fn interrupted_with(db: &mut Database, request: &Request, failed: std::ops::Range<usize>) -> i64 {
    let checked = check(&RealFs, request).unwrap();
    let id = plan(db, request, &checked, 1).unwrap();
    for record in &db.files(id).unwrap()[failed] {
        db.mark_error(record.id, "source: Input/output error (os error 5)")
            .unwrap();
    }
    db.set_import_state(id, ImportState::Interrupted, 1)
        .unwrap();
    id
}

/// Three files that fail for the first time stop the import as before, also
/// with one that failed before among them.
#[test]
fn three_files_that_fail_for_the_first_time_stop_a_resume() {
    let dir = TestDir::new();
    let card = eight_files(&dir);
    let request = request(&card, &dir.path().join("out"), "{name}{ext}");
    let mut db = database(&dir);
    let id = interrupted_with(&mut db, &request, 3..4);
    let bad = TestCard::bad(&[
        &card.files[2].path,
        &card.files[3].path,
        &card.files[4].path,
        &card.files[5].path,
    ]);
    let outcome = finished_through(&bad, &db, id, &card);
    assert!(outcome.interrupted, "{outcome:?}");
    assert_eq!(
        (outcome.verified, outcome.errors, outcome.pending),
        (2, 3, 3),
        "{outcome:?}"
    );
}

/// A card that answers and gives no file is not read to its end: each time
/// the import stops after the third file that fails for the first time.
#[test]
fn a_card_that_gives_no_file_stops_the_import_each_time() {
    let dir = TestDir::new();
    let names: Vec<(String, usize)> = (0..30).map(|i| (format!("P{i:02}.JPG"), 2000)).collect();
    let files: Vec<(&str, usize)> = names.iter().map(|(n, s)| (n.as_str(), *s)).collect();
    let card = card(&dir, &files);
    let request = request(&card, &dir.path().join("out"), "{name}{ext}");
    let mut db = database(&dir);
    let bad = TestCard::bad(&card.files.iter().map(|f| &f.path).collect::<Vec<_>>());
    let (id, first) = import(&bad, &mut db, &request, &AtomicBool::new(false));
    assert_eq!((first.verified, first.errors, first.pending), (0, 2, 28));
    for finished in 1..5 {
        let outcome = finished_through(&bad, &db, id, &card);
        assert!(outcome.interrupted, "{outcome:?}");
        assert_eq!(
            (outcome.errors, outcome.to_try_again, outcome.pending),
            (2 + 2 * finished, 2, 28 - 2 * finished),
            "{outcome:?}"
        );
    }
}

/// A card pulled out while files that failed before are read again, and
/// still found by the first checks: none of them fails for good (D43).
#[test]
fn a_card_pulled_out_among_files_that_failed_before_fails_none_for_good() {
    let dir = TestDir::new();
    let card = eight_files(&dir);
    let request = request(&card, &dir.path().join("out"), "{name}{ext}");
    let mut db = database(&dir);
    let id = interrupted_with(&mut db, &request, 1..7);
    let pulled = TestCard::pulled_at(&card.files[1].path);
    pulled.found_after_pull.store(4, Ordering::Relaxed);
    let outcome = finished_through(&pulled, &db, id, &card);
    assert!(outcome.card_gone(), "{outcome:?}");
    assert_eq!(
        (outcome.verified, outcome.errors, outcome.pending),
        (1, 0, 7),
        "{outcome:?}"
    );
    let then = finished_through(&TestCard::default(), &db, id, &card);
    assert!(then.is_clean(), "{then:?}");
}

/// Which files failed before is still known after the card was pulled out:
/// they do not stop the import that goes on then.
#[test]
fn a_card_pulled_out_does_not_forget_the_files_that_failed_before() {
    let dir = TestDir::new();
    let card = eight_files(&dir);
    let request = request(&card, &dir.path().join("out"), "{name}{ext}");
    let mut db = database(&dir);
    let id = interrupted_with(&mut db, &request, 1..5);
    let pulled = TestCard::pulled_at(&card.files[1].path);
    pulled.found_after_pull.store(6, Ordering::Relaxed);
    let outcome = finished_through(&pulled, &db, id, &card);
    assert!(outcome.card_gone(), "{outcome:?}");
    let bad = TestCard::bad(&card.files[1..5].iter().map(|f| &f.path).collect::<Vec<_>>());
    let then = finished_through(&bad, &db, id, &card);
    assert_eq!(
        (then.verified, then.errors, then.pending),
        (4, 4, 0),
        "{then:?}"
    );
}

#[test]
fn a_file_without_the_right_to_read_it_fails_by_itself() {
    use std::os::unix::fs::PermissionsExt;
    let dir = TestDir::new();
    let card = eight_files(&dir);
    let locked = &card.files[3].path;
    fs::set_permissions(locked, fs::Permissions::from_mode(0o000)).unwrap();
    let destination = dir.path().join("out");
    let request = request(&card, &destination, "{name}{ext}");
    let mut db = database(&dir);
    let (id, outcome) = import(&RealFs, &mut db, &request, &AtomicBool::new(false));
    fs::set_permissions(locked, fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!((outcome.verified, outcome.errors), (7, 1), "{outcome:?}");
    let error = db.files(id).unwrap()[3].error.clone().unwrap();
    assert!(error.starts_with("source: "), "{error}");
}

/// A power cut on FAT can leave a sidecar empty under its name.
#[test]
fn an_empty_sidecar_in_the_way_is_named_and_the_file_waits() {
    let dir = TestDir::new();
    let card = card(&dir, &[("P1.JPG", 1000)]);
    let destination = dir.path().join("out");
    fs::create_dir_all(&destination).unwrap();
    let empty = destination.join("P1.JPG.xmp");
    fs::write(&empty, b"").unwrap();
    let mut request = request(&card, &destination, "{name}{ext}");
    request.template = Some(Template {
        author: "Anna".to_owned(),
        ..Template::default()
    });
    let mut db = database(&dir);
    let (id, outcome) = import(&RealFs, &mut db, &request, &AtomicBool::new(false));
    assert_eq!((outcome.verified, outcome.pending), (0, 1), "{outcome:?}");
    let issue = db.files(id).unwrap()[0].error.clone().unwrap();
    assert_eq!(issue, format!("sidecar_empty: {}", empty.display()));
    assert_eq!(fs::read(&empty).unwrap(), b"", "it is not replaced");

    // Removed by the user, the import is finished.
    fs::remove_file(&empty).unwrap();
    let unfinished = db
        .unfinished_import("card", Some("1234-ABCD"), "LUMIX", "")
        .unwrap()
        .unwrap();
    let comparison = compare_with_source(&RealFs, &db, &unfinished, &card.root).unwrap();
    let resumed = go_on(&db, &comparison, &card.root, Resume::Finish);
    assert!(resumed.is_clean(), "{resumed:?}");
    assert!(fs::read_to_string(&empty).unwrap().contains("Anna"));
}

/// The card in `dir` with a file it cannot give, imported to its end: the
/// read failed, and again when the import was finished.
fn finished_with_an_error(dir: &TestDir, db: &mut Database) -> (Card, Request, i64) {
    use std::os::unix::fs::PermissionsExt;
    let card = card(
        dir,
        &[
            ("P1.JPG", 2000),
            ("P2.JPG", 3000),
            ("P3.JPG", 4000),
            ("P4.JPG", 0),
        ],
    );
    let request = request(&card, &dir.path().join("out"), "{name}{ext}");
    fs::set_permissions(&card.files[1].path, fs::Permissions::from_mode(0o000)).unwrap();
    let (id, first) = import(&RealFs, db, &request, &AtomicBool::new(false));
    assert!(first.interrupted, "{first:?}");
    let unfinished = db.import_to_go_on(id).unwrap().unwrap();
    let comparison = compare_with_source(&RealFs, db, &unfinished, &card.root).unwrap();
    let second = go_on(db, &comparison, &card.root, Resume::Finish);
    assert!(!second.interrupted, "{second:?}");
    assert_eq!(db.import_state(id).unwrap(), Some(ImportState::Finished));
    (card, request, id)
}

fn try_again(db: &Database, id: i64, card: &Card) -> Outcome {
    let import = db.import_to_go_on(id).unwrap().unwrap();
    let comparison = compare_to_try_again(&RealFs, db, &import, &card.root).unwrap();
    go_on(db, &comparison, &card.root, Resume::Finish)
}

fn issues(db: &Database, id: i64) -> Vec<String> {
    db.files(id)
        .unwrap()
        .into_iter()
        .map(|f| f.error.unwrap_or_default())
        .collect()
}

/// An import stopped earlier than another of the same card is finished by
/// its own plan, and the later one stays as it is (D51).
#[test]
fn an_older_stopped_import_is_finished_and_the_later_one_is_left() {
    let dir = TestDir::new();
    let card = eight_files(&dir);
    let mut db = database(&dir);
    let (older, first) = stopped_import(&dir, &mut db, &card);
    let mut later = older.clone();
    later.destination = dir.path().join("later");
    let stop = AtomicBool::new(false);
    let (second, _) = import(&StopsAfterFirst(&stop), &mut db, &later, &stop);
    let (later_files, later_copies) = (db.files(second).unwrap(), tree(&later.destination));

    let unfinished = db.import_to_go_on(first.id).unwrap().unwrap();
    assert_eq!(unfinished, first);
    let comparison = compare_with_source(&RealFs, &db, &unfinished, &card.root).unwrap();
    let outcome = go_on(&db, &comparison, &card.root, Resume::Finish);
    assert!(outcome.is_clean(), "{outcome:?}");
    assert_eq!(tree(&older.destination).len(), 8);
    assert_eq!(db.files(second).unwrap(), later_files);
    assert_eq!(tree(&later.destination), later_copies);
    assert_eq!(
        db.import_state(second).unwrap(),
        Some(ImportState::Interrupted)
    );
}

/// Tried again and failing once more, a file stays an error of its
/// finished import, which can be tried again; read at last, it is copied
/// in the same import (D51). A file of 0 bytes is not tried.
#[test]
fn a_file_tried_again_in_vain_stays_an_error_and_can_be_tried_again() {
    use std::os::unix::fs::PermissionsExt;
    let dir = TestDir::new();
    let mut db = database(&dir);
    let (card, request, id) = finished_with_an_error(&dir, &mut db);
    assert!(issues(&db, id)[1].starts_with(ISSUE_UNREADABLE));
    let finished = db.import_to_go_on(id).unwrap().unwrap();
    let comparison = compare_to_try_again(&RealFs, &db, &finished, &card.root).unwrap();
    assert_eq!((comparison.left, comparison.changed.len()), (1, 0));
    for earlier in [None, Some("mismatch"), Some("no_space")] {
        if let Some(earlier) = earlier {
            db.settle(db.files(id).unwrap()[1].id, earlier).unwrap();
        }
        let outcome = try_again(&db, id, &card);
        assert_eq!(
            (outcome.verified, outcome.errors, outcome.interrupted),
            (2, 2, false),
            "{outcome:?}"
        );
        assert!(issues(&db, id)[1].starts_with(ISSUE_UNREADABLE));
        assert_eq!(db.import_state(id).unwrap(), Some(ImportState::Finished));
    }
    fs::set_permissions(&card.files[1].path, fs::Permissions::from_mode(0o644)).unwrap();
    let outcome = try_again(&db, id, &card);
    assert_eq!((outcome.verified, outcome.errors), (3, 1), "{outcome:?}");
    assert_eq!(issues(&db, id), ["", "", "", ISSUE_EMPTY]);
    assert_eq!(tree(&request.destination), ["P1.JPG", "P2.JPG", "P3.JPG"]);
    assert_eq!(db.imports().unwrap().len(), 1);
}

/// A file changed on the card since is left out, not copied; those left
/// out or left by an ended import are not tried again (D40, D51).
#[test]
fn a_changed_file_is_left_out_when_the_import_is_tried_again() {
    use std::os::unix::fs::PermissionsExt;
    let dir = TestDir::new();
    let mut db = database(&dir);
    let (card, request, id) = finished_with_an_error(&dir, &mut db);
    fs::set_permissions(&card.files[1].path, fs::Permissions::from_mode(0o644)).unwrap();
    fs::write(&card.files[1].path, b"another photo").unwrap();
    let outcome = try_again(&db, id, &card);
    assert_eq!(
        (outcome.verified, outcome.errors, outcome.source_changed),
        (2, 2, 1),
        "{outcome:?}"
    );
    assert_eq!(issues(&db, id), ["", ISSUE_CHANGED, "", ISSUE_EMPTY]);
    assert_eq!(tree(&request.destination), ["P1.JPG", "P3.JPG"]);

    let file = db.files(id).unwrap()[1].id;
    for left in [ISSUE_CHANGED, ISSUE_ABANDONED, ISSUE_EMPTY] {
        db.settle(file, left).unwrap();
        let import = db.import_to_go_on(id).unwrap().unwrap();
        let comparison = compare_to_try_again(&RealFs, &db, &import, &card.root).unwrap();
        assert_eq!(
            (comparison.left, comparison.changed.len()),
            (0, 0),
            "{left}"
        );
    }
}

/// An import tried again has a break: it tells no speed and no time.
/// Stopped before its first file it is copied in one run, after a break.
#[test]
fn an_import_finished_after_a_break_tells_no_time() {
    let dir = TestDir::new();
    let card = card(&dir, &[("P1.JPG", 2000), ("P2.JPG", 3000)]);
    let request = request(&card, &dir.path().join("out"), "{name}{ext}");
    let mut db = database(&dir);
    let (id, _) = import(&RealFs, &mut db, &request, &AtomicBool::new(true));
    assert_eq!(db.import_state(id).unwrap(), Some(ImportState::Interrupted));
    let unfinished = db.import_to_go_on(id).unwrap().unwrap();
    let comparison = compare_with_source(&RealFs, &db, &unfinished, &card.root).unwrap();
    let outcome = go_on(&db, &comparison, &card.root, Resume::Finish);
    assert_eq!((outcome.verified, outcome.pending), (2, 0));
    assert!(db.is_resumed(id).unwrap());
    assert_eq!(db.imports().unwrap()[0].took, None);
}

#[test]
fn an_import_tried_again_tells_no_time() {
    let dir = TestDir::new();
    let card = card(&dir, &[("P1.JPG", 2000), ("P2.JPG", 3000)]);
    let request = request(&card, &dir.path().join("out"), "{name}{ext}");
    let mut db = database(&dir);
    let (id, _) = import(&RealFs, &mut db, &request, &AtomicBool::new(false));
    assert!(!db.is_resumed(id).unwrap());
    assert!(db.imports().unwrap()[0].took.is_some());
    try_again(&db, id, &card);
    assert!(db.is_resumed(id).unwrap());
    assert_eq!(db.imports().unwrap()[0].took, None);
}

/// Stopped while it is tried again and then ended, a file that failed
/// before keeps its reason.
#[test]
fn a_file_tried_again_and_left_keeps_its_reason() {
    let dir = TestDir::new();
    let mut db = database(&dir);
    let (card, _, id) = finished_with_an_error(&dir, &mut db);
    let import = db.import_to_go_on(id).unwrap().unwrap();
    let comparison = compare_to_try_again(&RealFs, &db, &import, &card.root).unwrap();
    db.settle(db.files(id).unwrap()[1].id, "mismatch").unwrap();
    go_on(&db, &comparison, &card.root, Resume::End);
    assert_eq!(issues(&db, id)[1], "mismatch");
    assert_eq!(db.import_state(id).unwrap(), Some(ImportState::Finished));
}

#[test]
fn only_after_an_import_without_errors_and_warnings() {
    let clean = || Outcome {
        verified: 3,
        ..Outcome::default()
    };
    assert!(clean().is_clean());
    let changes: [fn(&mut Outcome); 6] = [
        |o| o.interrupted = true,
        |o| o.source_changed = 1,
        |o| o.pending = 1,
        |o| o.errors = 1,
        |o| o.warnings = 1,
        |o| o.missing.push("P1.JPG".to_owned()),
    ];
    for (n, change) in changes.iter().enumerate() {
        let mut outcome = clean();
        change(&mut outcome);
        assert!(!outcome.is_clean(), "{n}");
    }
}

#[test]
fn the_file_on_the_card_is_that_of_the_plan_by_its_size_and_its_time() {
    let dir = TestDir::new();
    let path = dir.write("card/DCIM/100/P1.JPG", &[7; 100]);
    File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_times(
            FileTimes::new()
                .set_modified(UNIX_EPOCH + Duration::from_nanos(BASE_TIME.cast_unsigned())),
        )
        .unwrap();
    let planned = |size: u64, mtime_ns: i64| FileRecord {
        id: 1,
        position: 0,
        shot: 0,
        source_path: path.display().to_string(),
        size,
        mtime_ns,
        target_path: String::new(),
        sha1: None,
        state: FileState::Pending,
        duplicate: false,
        error: None,
        source_changed: false,
        session: None,
    };
    assert!(same_on_card(&path, &planned(100, BASE_TIME)));
    // Each alone tells another file (D40).
    assert!(!same_on_card(&path, &planned(101, BASE_TIME)));
    assert!(!same_on_card(
        &path,
        &planned(100, BASE_TIME + 7 * 60 * 1_000_000_000)
    ));
}

#[test]
fn a_file_found_on_disk_already_gets_no_sidecar() {
    let dir = TestDir::new();
    let card = card(&dir, &PAIR_AND_MORE);
    let destination = dir.path().join("out");
    fs::create_dir_all(&destination).unwrap();
    fs::copy(&card.files[2].path, destination.join("P2.JPG")).unwrap();
    let mut request = request(&card, &destination, "{name}{ext}");
    request.template = Some(Template {
        author: "Anna".to_owned(),
        ..Template::default()
    });
    let mut db = database(&dir);
    let (_, outcome) = import(&RealFs, &mut db, &request, &AtomicBool::new(false));
    assert_eq!(outcome.duplicates, 1, "{outcome:?}");
    let files = tree(&destination);
    // The copy of the user stays as it is, with nothing next to it.
    assert!(files.iter().any(|f| f == "P1.JPG.xmp"), "{files:?}");
    assert!(!files.iter().any(|f| f == "P2.JPG.xmp"), "{files:?}");
}

/// With the clock of the camera corrected (D79) the copies go by the
/// corrected time; their bytes and the keys of their shots are the same,
/// and the Log has the time of the camera and the shift.
#[test]
fn a_corrected_clock_moves_the_copies_and_nothing_else() {
    let pattern = "{date}/{HH}{mm}{ss}_{name}{ext}";
    let imported = |shifts: &Shifts| {
        let dir = TestDir::new();
        let mut card = card(&dir, &[("P1.JPG", 1000), ("P1.RW2", 3000)]);
        shifts.correct_source(&mut card.files);
        let destination = dir.path().join("out");
        let request = request(&card, &destination, pattern);
        let mut db = database(&dir);
        let (id, outcome) = import(&RealFs, &mut db, &request, &AtomicBool::new(false));
        assert_eq!(outcome.verified, 2, "{outcome:?}");
        let files = db.files(id).unwrap();
        let sums: Vec<_> = files.iter().map(|f| f.sha1.clone()).collect();
        let on_disk = db.photos_on_disk().unwrap();
        let keys: Vec<_> = on_disk.into_iter().map(|f| f.key).collect();
        (tree(&destination), sums, keys, db.times_of(id).unwrap())
    };
    let day = 23 * 3_600 + 59 * 60;
    let (paths, sums, keys, times) = imported(&Shifts::new([("DC-S5M2".to_owned(), day)]));
    let (plain_paths, plain_sums, plain_keys, plain_times) = imported(&Shifts::default());
    let has = |paths: &[String], path: &str| paths.iter().any(|p| p == path);
    assert!(
        has(&paths, "2026-10-26/090412_P1.JPG") && has(&paths, "2026-10-26/090412_P1.RW2"),
        "{paths:?}"
    );
    assert!(
        has(&plain_paths, "2026-10-25/090512_P1.JPG"),
        "{plain_paths:?}"
    );
    assert_eq!((sums, keys), (plain_sums, plain_keys));
    let camera_time = || Some("2026-10-25 09:05:12".to_owned());
    assert_eq!(times, [(camera_time(), day), (camera_time(), day)]);
    assert_eq!(plain_times, [(camera_time(), 0), (camera_time(), 0)]);
}

/// A video that names its camera, imported alone, goes by the corrected
/// clock into the folder of its camera, and the import tells of the clock
/// (D81). What is on disk is known by the same key as before.
#[test]
fn a_video_imported_alone_goes_by_the_clock_of_its_camera() {
    let film = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/film/P1000005.MP4"
    );
    let dir = TestDir::new();
    let mut card = card(&dir, &[("P1000005.MP4", 1)]);
    fs::copy(film, &card.files[0].path).unwrap();
    let size = fs::metadata(film).unwrap().len();
    let head = scan::Head::read(&card.files[0].path, Kind::Video);
    let file = &mut card.files[0];
    file.size = size;
    file.camera.clone_from(&head.camera);
    file.key = head.key(Kind::Video, size);
    assert_eq!(
        file.key.as_deref(),
        Some(format!("video {size} 1792918860").as_str())
    );
    let shifts = Shifts::new([("DC-S5M2".to_owned(), 3_600)]);
    shifts.correct_source(&mut card.files);
    let destination = dir.path().join("out");
    let request = request(&card, &destination, "{camera}/{HH}{mm}_{name}{ext}");
    let mut db = database(&dir);
    let (id, outcome) = import(&RealFs, &mut db, &request, &AtomicBool::new(false));
    assert_eq!(outcome.verified, 1, "{outcome:?}");
    assert_eq!(
        db.corrected_clocks(id).unwrap(),
        [("DC-S5M2".to_owned(), 3_600)]
    );
    let files = tree(&destination);
    assert!(
        files.iter().any(|f| f == "DC-S5M2/1005_P1000005.MP4"),
        "{files:?}"
    );
}

/// A file whose name is not in UTF-8 is not copied, and the Log does not
/// offer to try it again: trying would change nothing.
#[test]
fn a_file_named_outside_utf8_is_not_offered_again_in_the_log() {
    use std::os::unix::ffi::OsStrExt;
    let dir = TestDir::new();
    let mut card = card(&dir, &[("P1.JPG", 1000), ("P2.JPG", 1000)]);
    let path = card.files[1]
        .path
        .with_file_name(std::ffi::OsStr::from_bytes(b"\xb3\xf3d.JPG"));
    fs::rename(&card.files[1].path, &path).unwrap();
    card.files[1].path = path;
    let destination = dir.path().join("out");
    let request = request(&card, &destination, "{name}{ext}");
    let mut db = database(&dir);
    let (id, outcome) = import(&RealFs, &mut db, &request, &AtomicBool::new(false));
    assert_eq!(outcome.to_try_again, 0, "{outcome:?}");
    let listed = db.imports().unwrap();
    let listing = listed.iter().find(|l| l.id == id).unwrap();
    assert_eq!(listing.to_try_again, 0, "the Log offers to try it again");
}

/// How an import ended, without its events on the way.
fn last_event(events: &async_channel::Receiver<Event>) -> Event {
    let mut last = None;
    while let Ok(event) = events.recv_blocking() {
        last = Some(event);
    }
    last.expect("an import ends with an event")
}

/// The copies would be gone with the sandbox: nothing starts, nothing is
/// written and nothing gets into the Log.
#[test]
#[ignore = "needs a root in memory: tests/sandbox-memory.sh"]
fn no_import_starts_into_the_memory_of_a_sandbox() {
    let dir = TestDir::new();
    let card = card(&dir, &[("P1.JPG", 1000)]);
    let destination = dir.path().join("Pictures");
    let request = request(&card, &destination, "{YYYY}/{name}{ext}");
    // Also with the folder made there before.
    for made in [false, true] {
        if made {
            fs::create_dir(&destination).unwrap();
        }
        let path = dir.path().join("db/harvest.sqlite3");
        let stop = Arc::new(AtomicBool::new(false));
        let last = last_event(&start(RealFs, request.clone(), path, stop));
        assert!(
            matches!(&last, Event::Refused(Refused::NoAccess(path)) if *path == destination),
            "{last:?}"
        );
        assert!(tree(&destination).is_empty());
        assert!(database(&dir).imports().unwrap().is_empty());
    }
}

/// The access to the destination was taken away since the import stopped:
/// it waits as it was, and can be ended.
#[test]
#[ignore = "needs a root in memory: tests/sandbox-memory.sh"]
fn no_import_goes_on_into_the_memory_of_a_sandbox() {
    let dir = TestDir::new();
    let card = card(&dir, &[("P1.JPG", 1000), ("P2.JPG", 1000)]);
    let destination = dir.path().join("Pictures");
    let request = request(&card, &destination, "{name}{ext}");
    let patterns = Patterns::parse(&request.pattern, None).unwrap();
    let mut db = database(&dir);
    let id = plan(&mut db, &request, &patterns, 1).unwrap();
    let unfinished = || {
        db.unfinished_import("card", Some("1234-ABCD"), "LUMIX", "")
            .unwrap()
    };
    let comparison = compare_with_source(&RealFs, &db, &unfinished().unwrap(), &card.root).unwrap();
    let go_on = |how| {
        let path = dir.path().join("db/harvest.sqlite3");
        let stop = Arc::new(AtomicBool::new(false));
        let root = card.root.clone();
        last_event(&resume(RealFs, comparison.clone(), root, how, path, stop))
    };
    let last = go_on(Resume::Finish);
    assert!(
        matches!(&last, Event::Refused(Refused::NoAccess(path)) if *path == destination),
        "{last:?}"
    );
    assert!(tree(&destination).is_empty());
    let files = db.files(id).unwrap();
    assert!(files.iter().all(|f| f.state == FileState::Pending));
    assert_eq!(unfinished().map(|u| u.id), Some(id));
    let last = go_on(Resume::End);
    assert!(matches!(last, Event::Finished { .. }), "{last:?}");
    assert_eq!(unfinished().map(|u| u.id), None);
}
