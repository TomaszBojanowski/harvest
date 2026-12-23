// SPDX-License-Identifier: GPL-3.0-or-later

//! Reading a source: its photos and videos, with the time each was taken
//! (PLAN.md 4.2, 4.4). A scan runs on a thread of its own and reports to
//! the window through [`Event`]s, so the window never waits for the card
//! (PLAN.md 1.4).
//!
//! The time comes from EXIF `DateTimeOriginal` for photos and from `mvhd`
//! for videos; a file without one gets the time it was modified, marked as
//! such.

use std::fs;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use gtk::glib;

use crate::dates::LocalTime;
use crate::on_disk::{self, OnDisk};
use crate::{db, metadata, mp4, source_file};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Photo,
    Raw,
    Video,
}

/// Where the time of a file comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DateSource {
    /// EXIF `DateTimeOriginal`, with `SubSecTimeOriginal`.
    Exif,
    /// The `mvhd` box of the video, in UTC, as local time.
    Video,
    /// The time the file was modified: the file has no time of its own.
    Modified,
}

#[derive(Clone, Debug)]
pub(crate) struct Taken {
    /// With the clock of the camera corrected, when it is (D79).
    pub(crate) time: LocalTime,
    pub(crate) source: DateSource,
    /// How it was corrected.
    pub(crate) shift: Option<Shift>,
}

/// The correction of the clock of a camera in one time (`clock_shift.rs`).
#[derive(Clone, Debug)]
pub(crate) struct Shift {
    /// In seconds.
    pub(crate) by: i64,
    /// The model of the camera.
    pub(crate) camera: String,
    /// The time as the camera wrote it.
    pub(crate) camera_time: LocalTime,
}

impl Taken {
    /// `time` as the camera or the file has it.
    pub(crate) fn new(time: LocalTime, source: DateSource) -> Self {
        Self {
            time,
            source,
            shift: None,
        }
    }

    /// The time as the camera wrote it, whatever it is corrected by.
    pub(crate) fn camera_time(&self) -> &LocalTime {
        self.shift.as_ref().map_or(&self.time, |s| &s.camera_time)
    }
}

#[derive(Clone, Debug)]
pub(crate) struct MediaFile {
    pub(crate) path: PathBuf,
    /// The path from the folder scanned, as people see it.
    pub(crate) name: String,
    pub(crate) kind: Kind,
    pub(crate) size: u64,
    /// The time it was modified, in nanoseconds since 1970: with the path
    /// and size, the key of its thumbnail.
    pub(crate) mtime_ns: i128,
    pub(crate) taken: Option<Taken>,
    /// The model of the camera, from the EXIF of a photo.
    pub(crate) camera: Option<String>,
    /// Of a video, in seconds.
    pub(crate) duration: Option<f64>,
    /// The key of its shot (D46).
    pub(crate) key: Option<String>,
    /// What the photos on disk say of it.
    pub(crate) on_disk: OnDisk,
}

#[derive(Debug, Default)]
pub(crate) struct Contents {
    /// In the order they were taken; files without a time last.
    pub(crate) files: Vec<MediaFile>,
    /// Files that are neither photos nor videos.
    pub(crate) others: Vec<PathBuf>,
    /// Folders and files that cannot be read, with the reason.
    pub(crate) unreadable: Vec<(PathBuf, String)>,
}

pub(crate) enum Event {
    /// `done` of the `total` photos and videos found have their time.
    Progress { done: usize, total: usize },
    /// The folder scanned itself cannot be read when it is an error.
    Finished(io::Result<Contents>),
}

/// Nested deeper than this, a folder is not looked into: a scan reports it
/// as unreadable, the Rename view leaves it out.
pub(crate) const MAX_DEPTH: usize = 32;

/// How often progress is reported.
const PROGRESS_EVERY: Duration = Duration::from_millis(100);

/// `HARVEST_DEBUG_MEETING=1` makes the end of a scan and that of looking
/// through the photos on disk meet (debug builds, for the trial on a real
/// card): the photos on disk are looked through once a scan has looked for
/// its files among them, and the scan tells what it found after that.
#[cfg(debug_assertions)]
pub(crate) mod meeting {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};

    static RECOGNIZED: AtomicBool = AtomicBool::new(false);
    static LOOKED_THROUGH: AtomicBool = AtomicBool::new(false);

    /// Waits for `what`, for as long as a large card is read at most.
    fn wait_for(what: &AtomicBool) {
        let started = Instant::now();
        while !what.load(Ordering::Relaxed) && started.elapsed() < Duration::from_secs(120) {
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn asked() -> bool {
        std::env::var_os("HARVEST_DEBUG_MEETING").is_some()
    }

    /// A scan has looked for its files among the photos on disk.
    pub(crate) fn recognized() {
        if asked() {
            RECOGNIZED.store(true, Ordering::Relaxed);
            wait_for(&LOOKED_THROUGH);
            // The window hears of it before it hears of the scan.
            std::thread::sleep(Duration::from_millis(500));
        }
    }

    pub(crate) fn before_looking_through() {
        if asked() {
            wait_for(&RECOGNIZED);
        }
    }

    pub(crate) fn looked_through() {
        LOOKED_THROUGH.store(true, Ordering::Relaxed);
    }
}

/// Scans `root` and the folders in it on a new thread, each file told by
/// the photos on disk of `database` when there is one (D46). Setting
/// `stop` ends the scan without a [`Event::Finished`].
pub(crate) fn start(
    root: PathBuf,
    database: Option<PathBuf>,
    stop: Arc<AtomicBool>,
) -> async_channel::Receiver<Event> {
    let (tx, rx) = async_channel::unbounded();
    let spawned = thread::Builder::new()
        .name("scan".into())
        .spawn(move || run(&root, database.as_deref(), &stop, &tx));
    if let Err(e) = spawned {
        glib::g_warning!("harvest", "cannot start a scan: {e}");
    }
    rx
}

fn run(root: &Path, database: Option<&Path>, stop: &AtomicBool, tx: &async_channel::Sender<Event>) {
    let started = Instant::now();
    let listing = match list(root, stop) {
        Ok(listing) => listing,
        Err(e) => {
            let _ = tx.send_blocking(Event::Finished(Err(e)));
            return;
        }
    };
    // The listing stopped half way.
    if stop.load(Ordering::Relaxed) {
        return;
    }
    let total = listing.media.len();
    if tx
        .send_blocking(Event::Progress { done: 0, total })
        .is_err()
    {
        return;
    }

    let zone = glib::TimeZone::local();
    let mut files = Vec::with_capacity(total);
    let mut reported = Instant::now();
    for (i, found) in listing.media.into_iter().enumerate() {
        if stop.load(Ordering::Relaxed) {
            return;
        }
        let head = Head::read(&found.path, found.kind);
        let key = head.key(found.kind, found.size);
        let taken = time_of(&found, head.exif, head.movie.as_ref(), &zone);
        files.push(MediaFile {
            camera: head.camera,
            duration: head.movie.and_then(|h| h.duration),
            name: display_name(&found.path, root),
            path: found.path,
            kind: found.kind,
            size: found.size,
            mtime_ns: found.modified.map_or(0, nanos_since_epoch),
            taken,
            key,
            on_disk: OnDisk::New,
        });
        if reported.elapsed() >= PROGRESS_EVERY {
            reported = Instant::now();
            let progress = Event::Progress { done: i + 1, total };
            if tx.send_blocking(progress).is_err() {
                return;
            }
        }
    }
    if let Some(database) = database
        && let Err(e) =
            db::Database::open(database).and_then(|db| on_disk::recognize(&db, &mut files, stop))
    {
        glib::g_warning!("harvest", "cannot tell the shots imported already: {e}");
    }
    #[cfg(debug_assertions)]
    if database.is_some() {
        meeting::recognized();
    }
    in_order(&mut files);
    glib::g_debug!(
        "harvest",
        "scanned {} in {:.1} s: {} photos and videos, {} other files, {} unreadable",
        root.display(),
        started.elapsed().as_secs_f64(),
        files.len(),
        listing.others.len(),
        listing.unreadable.len()
    );
    let _ = tx.send_blocking(Event::Finished(Ok(Contents {
        files,
        others: listing.others,
        unreadable: listing.unreadable,
    })));
}

/// What a file says of itself in its header.
pub(crate) struct Head {
    /// EXIF `DateTimeOriginal` of a photo, with `SubSecTimeOriginal`.
    pub(crate) exif: Option<LocalTime>,
    /// The model of the camera of a photo or a video (D81).
    pub(crate) camera: Option<String>,
    pub(crate) movie: Option<mp4::MovieHeader>,
}

impl Head {
    /// Reads only the header of the file at `path`, of `kind`.
    pub(crate) fn read(path: &Path, kind: Kind) -> Self {
        match kind {
            Kind::Photo | Kind::Raw => {
                let details = metadata::photo_details(path);
                Self {
                    exif: details.time,
                    camera: details.camera,
                    movie: None,
                }
            }
            Kind::Video => {
                let movie = movie_header(path);
                Self {
                    exif: None,
                    camera: movie.as_ref().and_then(|movie| movie.camera.clone()),
                    movie,
                }
            }
        }
    }

    /// The key of the shot of a file of `kind` and `size` (D46).
    pub(crate) fn key(&self, kind: Kind, size: u64) -> Option<String> {
        on_disk::key(
            kind,
            size,
            self.exif.as_ref(),
            self.camera.as_deref(),
            self.movie.as_ref().and_then(|h| h.created),
        )
    }
}

/// Puts `files` in the order they were taken, those without a time last.
pub(crate) fn in_order(files: &mut [MediaFile]) {
    files.sort_by(|a, b| by_time(a, b).then_with(|| a.path.cmp(&b.path)));
}

fn by_time(a: &MediaFile, b: &MediaFile) -> std::cmp::Ordering {
    match (&a.taken, &b.taken) {
        (Some(a), Some(b)) => a.time.cmp(&b.time),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => std::cmp::Ordering::Equal,
    }
}

/// The kind of a file from its extension, in any case. RAW files are
/// listed as well: PLAN.md 2 imports the other images on the card too.
pub(crate) fn kind_of(path: &Path) -> Option<Kind> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "jpg" | "jpeg" | "heic" | "heif" | "hif" | "hsp" | "avif" | "png" | "tif" | "tiff"
        | "webp" => Some(Kind::Photo),
        "rw2" | "raw" | "dng" | "cr2" | "cr3" | "crw" | "nef" | "nrw" | "arw" | "srf" | "sr2"
        | "orf" | "raf" | "pef" | "srw" | "rwl" | "3fr" | "iiq" | "x3f" | "erf" | "kdc" | "mrw" => {
            Some(Kind::Raw)
        }
        "mp4" | "mov" | "m4v" => Some(Kind::Video),
        _ => None,
    }
}

/// A photo or video found in a folder.
#[derive(Debug)]
pub(crate) struct Found {
    pub(crate) path: PathBuf,
    pub(crate) kind: Kind,
    pub(crate) size: u64,
    pub(crate) modified: Option<SystemTime>,
}

#[derive(Debug, Default)]
pub(crate) struct Listing {
    pub(crate) media: Vec<Found>,
    pub(crate) others: Vec<PathBuf>,
    /// Folders and files that cannot be read, with the reason.
    pub(crate) unreadable: Vec<(PathBuf, String)>,
}

/// The files in `root` and the folders in it. Hidden files and folders
/// (`.fseventsd`, `._P1000001.JPG` from macOS) are left out; links to
/// files count as the files, links to folders are not followed.
pub(crate) fn list(root: &Path, stop: &AtomicBool) -> io::Result<Listing> {
    let mut listing = Listing::default();
    let entries = source_file::read_dir(root)?;
    let mut folders = vec![(root.to_path_buf(), 0, Some(entries))];
    while let Some((folder, depth, entries)) = folders.pop() {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        let entries = match entries.map_or_else(|| source_file::read_dir(&folder), Ok) {
            Ok(entries) => entries,
            Err(e) => {
                listing.unreadable.push((folder, e.to_string()));
                continue;
            }
        };
        for entry in entries {
            let entry = match entry {
                Ok(entry) => entry,
                Err(e) => {
                    listing.unreadable.push((folder.clone(), e.to_string()));
                    continue;
                }
            };
            if entry.name.as_bytes().starts_with(b".") {
                continue;
            }
            let path = entry.path;
            if entry.is_dir {
                if depth < MAX_DEPTH {
                    folders.push((path, depth + 1, None));
                } else {
                    listing
                        .unreadable
                        .push((path, "too many folders inside each other".into()));
                }
                continue;
            }
            let meta = match fs::metadata(&path) {
                Ok(meta) => meta,
                Err(e) => {
                    listing.unreadable.push((path, e.to_string()));
                    continue;
                }
            };
            if !meta.is_file() {
                continue;
            }
            match kind_of(&path) {
                Some(kind) => listing.media.push(Found {
                    path,
                    kind,
                    size: meta.len(),
                    modified: meta.modified().ok(),
                }),
                None => listing.others.push(path),
            }
        }
    }
    Ok(listing)
}

pub(crate) fn time_of(
    found: &Found,
    exif: Option<LocalTime>,
    header: Option<&mp4::MovieHeader>,
    zone: &glib::TimeZone,
) -> Option<Taken> {
    let own = match found.kind {
        Kind::Photo | Kind::Raw => exif.map(|time| Taken::new(time, DateSource::Exif)),
        Kind::Video => header
            .and_then(|h| h.created)
            .and_then(|secs| LocalTime::from_unix(secs, zone))
            .map(|time| Taken::new(time, DateSource::Video)),
    };
    own.or_else(|| {
        let modified = found.modified?;
        let secs = match modified.duration_since(UNIX_EPOCH) {
            Ok(d) => i64::try_from(d.as_secs()).ok()?,
            Err(e) => -i64::try_from(e.duration().as_secs()).ok()?,
        };
        Some(Taken::new(
            LocalTime::from_unix(secs, zone)?,
            DateSource::Modified,
        ))
    })
}

fn movie_header(path: &Path) -> Option<mp4::MovieHeader> {
    let mut file = metadata::head::open(path).ok()?;
    mp4::movie_header(&mut file).ok()?
}

pub(crate) fn nanos_since_epoch(time: SystemTime) -> i128 {
    match time.duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_nanos() as i128,
        Err(e) => -(e.duration().as_nanos() as i128),
    }
}

/// `103_PANA/P1034126.JPG` for a file in `root/103_PANA`.
fn display_name(path: &Path, root: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .display()
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metadata;

    /// A folder of its own under the temporary folder, removed afterwards.
    struct TestDir(PathBuf);

    impl TestDir {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!("harvest-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn file(&self, name: &str, contents: &[u8]) -> PathBuf {
            let path = self.0.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, contents).unwrap();
            path
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn scan(root: &Path) -> io::Result<Contents> {
        let (tx, rx) = async_channel::unbounded();
        run(root, None, &AtomicBool::new(false), &tx);
        drop(tx);
        let mut finished = None;
        while let Ok(event) = rx.recv_blocking() {
            if let Event::Finished(result) = event {
                finished = Some(result);
            }
        }
        finished.expect("a scan always finishes")
    }

    #[test]
    fn files_are_told_apart_by_their_extension() {
        assert_eq!(kind_of(Path::new("P1034126.JPG")), Some(Kind::Photo));
        assert_eq!(kind_of(Path::new("a.jpeg")), Some(Kind::Photo));
        assert_eq!(kind_of(Path::new("P1034577.RW2")), Some(Kind::Raw));
        assert_eq!(kind_of(Path::new("P1034609.MP4")), Some(Kind::Video));
        assert_eq!(kind_of(Path::new("clip.mov")), Some(Kind::Video));
        assert_eq!(kind_of(Path::new("notes.txt")), None);
        assert_eq!(kind_of(Path::new("JPG")), None);
    }

    #[test]
    fn a_card_is_listed_with_the_time_of_each_file() {
        if let Err(e) = metadata::init() {
            crate::test_env::skip(
                "a_card_is_listed_with_the_time_of_each_file",
                &e.to_string(),
            );
            return;
        }
        let dir = TestDir::new("scan");
        let exif = metadata::tests::exif_jpeg;
        dir.file(
            "103_PANA/P1034578.JPG",
            &exif("2026:10:07 20:03:05", Some("1")),
        );
        dir.file(
            "103_PANA/P1034577.JPG",
            &exif("2026:10:07 20:03:04", Some("832")),
        );
        dir.file(
            "103_PANA/P1034577.RW2",
            &exif("2026:10:07 20:03:04", Some("832")),
        );
        // No EXIF: the time it was modified.
        dir.file("103_PANA/P1034579.JPG", b"\xFF\xD8\xFF\xD9");
        dir.file("103_PANA/notes.txt", b"");
        dir.file("103_PANA/._P1034577.JPG", b"");
        dir.file(".fseventsd/x.jpg", b"");

        let contents = scan(&dir.0).unwrap();
        let names: Vec<_> = contents.files.iter().map(|f| f.name.as_str()).collect();
        // The JPEG and the RAW of one shot side by side, by time then path.
        assert_eq!(
            names,
            [
                "103_PANA/P1034577.JPG",
                "103_PANA/P1034577.RW2",
                "103_PANA/P1034578.JPG",
                "103_PANA/P1034579.JPG"
            ]
        );
        let first = &contents.files[0];
        assert_eq!(first.kind, Kind::Photo);
        let taken = first.taken.as_ref().unwrap();
        assert_eq!(taken.source, DateSource::Exif);
        assert_eq!(taken.time.iso(), "2026-10-07 20:03:04.832");
        assert_eq!(contents.files[1].kind, Kind::Raw);
        assert_eq!(
            contents.files[3].taken.as_ref().map(|t| t.source),
            Some(DateSource::Modified)
        );
        // The time of the file itself gives no key.
        let keys: Vec<_> = contents.files.iter().map(|f| f.key.as_deref()).collect();
        let size = exif("2026:10:07 20:03:04", Some("832")).len();
        let later = exif("2026:10:07 20:03:05", Some("1")).len();
        assert_eq!(
            keys,
            [
                Some(format!("photo {size} 2026-10-07 20:03:04.832 ").as_str()),
                Some(format!("raw {size} 2026-10-07 20:03:04.832 ").as_str()),
                Some(format!("photo {later} 2026-10-07 20:03:05.1 ").as_str()),
                None
            ]
        );
        assert_eq!(contents.others, [dir.0.join("103_PANA/notes.txt")]);
        assert!(contents.unreadable.is_empty());
    }

    #[test]
    fn a_video_has_the_time_of_mvhd_in_local_time() {
        let dir = TestDir::new("scan-video");
        // moov with a version 0 mvhd: 2026-10-09 09:37:13 UTC.
        let mut mvhd = vec![0, 0, 0, 0];
        mvhd.extend_from_slice(&((1_791_538_633u64 + 2_082_844_800) as u32).to_be_bytes());
        mvhd.extend_from_slice(&[0; 92]);
        let mut moov = ((mvhd.len() + 16) as u32).to_be_bytes().to_vec();
        moov.extend_from_slice(b"moov");
        moov.extend_from_slice(&((mvhd.len() + 8) as u32).to_be_bytes());
        moov.extend_from_slice(b"mvhd");
        moov.extend_from_slice(&mvhd);
        let path = dir.file("P1034609.MP4", &moov);

        let zone = glib::TimeZone::from_identifier(Some("Europe/Warsaw")).unwrap();
        let header = movie_header(&path);
        let found = Found {
            path,
            kind: Kind::Video,
            size: 0,
            modified: None,
        };
        let taken = time_of(&found, None, header.as_ref(), &zone).unwrap();
        assert_eq!(taken.source, DateSource::Video);
        assert_eq!(taken.time.iso(), "2026-10-09 11:37:13");
    }

    #[test]
    fn a_folder_that_cannot_be_read_is_reported() {
        let dir = TestDir::new("scan-missing");
        assert!(scan(&dir.0.join("DCIM")).is_err());

        dir.file("DCIM/100/a.jpg", b"");
        let locked = dir.0.join("DCIM/101");
        fs::create_dir_all(&locked).unwrap();
        fs::write(locked.join("b.jpg"), b"").unwrap();
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
        let contents = scan(&dir.0.join("DCIM"));
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
        let contents = contents.unwrap();
        assert_eq!(contents.files.len(), 1);
        // Root reads anything; elsewhere the folder is reported.
        if !contents.unreadable.is_empty() {
            assert_eq!(contents.unreadable[0].0, locked);
        }
    }

    #[test]
    fn a_file_without_the_right_to_read_it_is_still_a_shot() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TestDir::new("scan-locked-file");
        dir.file("DCIM/100/a.jpg", b"");
        let locked = dir.0.join("DCIM/100/b.jpg");
        fs::write(&locked, b"").unwrap();
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
        let contents = scan(&dir.0.join("DCIM"));
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o644)).unwrap();
        let contents = contents.unwrap();
        let names: Vec<&str> = contents.files.iter().map(|f| f.name.as_str()).collect();
        assert!(names.iter().any(|n| n.ends_with("b.jpg")), "{names:?}");
        assert!(contents.unreadable.is_empty(), "{:?}", contents.unreadable);
    }

    #[test]
    fn a_stopped_scan_does_not_finish() {
        let dir = TestDir::new("scan-stop");
        dir.file("a.jpg", b"");
        let (tx, rx) = async_channel::unbounded();
        run(&dir.0, None, &AtomicBool::new(true), &tx);
        drop(tx);
        while let Ok(event) = rx.recv_blocking() {
            assert!(!matches!(event, Event::Finished(_)));
        }
    }
}
