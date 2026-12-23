// SPDX-License-Identifier: GPL-3.0-or-later

//! The photos and videos on disk (PLAN.md 4.7, D46): the copies of earlier
//! imports and what other programs put in the folders of photos, each with
//! the key of its shot, so that a scan of a card tells the shots imported
//! already without reading whole files. A file with no time of its own has
//! no key and is told by its contents, read only when a copy on disk has
//! its size (D105).
//!
//! The key is a judgement, not a proof: a file known by its key never
//! counts for the deletion gate, only the sums read in an import do (D47).
//!
//! The photos on disk are looked through at every start, on a thread of
//! their own (D49): the pictures folder and every destination of an import.
//! Only the header of a file is read, as on a card (`source_file`: without
//! a change of its time of access), and nothing is written there; a file
//! of the size and time of modification it had is not read again, so a
//! pass cut short goes on where it stopped the next time.

use std::collections::{HashMap, HashSet};
use std::fs::{self, Metadata};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread;
use std::time::Instant;

use gtk::glib;

use crate::copy::{self, is_in_sandbox_memory};
use crate::dates::LocalTime;
use crate::db::{Database, DbError, DiskFile, PathAndSum};
use crate::import::existing_folder;
use crate::metadata;
use crate::scan::{self, Head, Kind, MediaFile};

/// What the photos on disk say of a file of a source (D46).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum OnDisk {
    /// No photo on disk has its key, or the contents of a file without one:
    /// a new file.
    #[default]
    New,
    /// A photo on disk has its key and its size: this one.
    There(PathBuf),
    /// Its key or its contents are known, but no file of its size is at the path of the
    /// copy.
    Gone(PathBuf),
}

/// What the photos on disk in `database` say of each of `files`, by key;
/// a copy is only looked at with `stat`. A file in a folder chosen as a
/// source that is itself among the photos on disk is its own copy. A file
/// without a key is told by its size and its sum ([`Sums`], D105); one that
/// an import marked has its copy while that is in place. Setting `stop`
/// leaves the files not looked at yet as they are.
pub(crate) fn recognize(
    database: &Database,
    files: &mut [MediaFile],
    stop: &AtomicBool,
) -> Result<(), DbError> {
    let mut sums = None;
    for file in files {
        if stop.load(Ordering::Relaxed) {
            return Ok(());
        }
        let copies = match (&file.key, &file.on_disk) {
            (Some(key), _) => database.copies_of(key)?,
            (None, OnDisk::There(copy)) if in_place(copy, file.size) => continue,
            (None, _) => {
                if sums.is_none() {
                    sums = Some(Sums::of(database)?);
                }
                (sums.as_ref()).map_or_else(Vec::new, |sums| sums.copies_of(file, stop))
            }
        };
        let there = |copy: &&String| in_place(Path::new(copy), file.size);
        file.on_disk = match (copies.iter().find(there), copies.first(), &file.on_disk) {
            (Some(copy), _, _) => OnDisk::There(copy.into()),
            (None, Some(copy), _) => OnDisk::Gone(copy.into()),
            (None, None, OnDisk::There(copy)) if file.key.is_none() => OnDisk::Gone(copy.clone()),
            (None, None, _) => OnDisk::New,
        };
    }
    Ok(())
}

/// What the imports know of files by their contents, for those without a
/// time of their own, which have no key (D105): screenshots of other apps,
/// pictures saved from a message, videos some apps write.
struct Sums {
    /// The copies on disk with a sum, by size.
    copies: HashMap<u64, Vec<PathAndSum>>,
    /// The sums read in an import, by the size and time of modification of
    /// the file in its source: the path there, and the sum.
    read: HashMap<(u64, i64), Vec<PathAndSum>>,
}

impl Sums {
    fn of(database: &Database) -> Result<Self, DbError> {
        Ok(Self {
            copies: database.copies_by_size()?,
            read: database.sums_without_key()?,
        })
    }

    /// The copies on disk with the contents of `file`. It is read only when
    /// a copy has its size, and not even then when an import read it at
    /// this path, with this size and time of modification, as a photo on
    /// disk is not read again either.
    fn copies_of(&self, file: &MediaFile, stop: &AtomicBool) -> Vec<String> {
        let Some(copies) = self.copies.get(&file.size) else {
            return Vec::new();
        };
        let known = (i64::try_from(file.mtime_ns).ok())
            .and_then(|mtime| self.read.get(&(file.size, mtime)))
            .and_then(|read| read.iter().find(|(path, _)| file.path.ends_with(path)))
            .map(|(_, sum)| sum.clone());
        let sum = match known {
            Some(sum) => sum,
            None => match copy::sum_of_source(&file.path, file.size, stop) {
                Ok(Some(sum)) => sum,
                Ok(None) => return Vec::new(),
                Err(e) => {
                    let path = file.path.display();
                    glib::g_debug!("harvest", "cannot tell whether {path} is on disk: {e}");
                    return Vec::new();
                }
            },
        };
        (copies.iter())
            .filter(|(_, of_copy)| *of_copy == sum)
            .map(|(path, _)| path.clone())
            .collect()
    }
}

/// The copy at `copy` is in place: a file of `size` bytes, or a link to
/// one, since a photo moved and linked back is still on disk. This only
/// tells and counts; where the import writes, a link is no file
/// (`import::same_size_file`).
pub(crate) fn in_place(copy: &Path, size: u64) -> bool {
    fs::metadata(copy).is_ok_and(|m| m.is_file() && m.len() == size)
}

/// When a file was modified, in nanoseconds since 1970, as the table of the
/// photos on disk keeps it.
pub(crate) fn mtime_ns(meta: &Metadata) -> Option<i64> {
    meta.mtime()
        .checked_mul(1_000_000_000)?
        .checked_add(meta.mtime_nsec())
}

/// The key of the shot of a file: its kind and size, and the time it has
/// of its own — EXIF `DateTimeOriginal` with its fraction and the camera
/// of a photo, the `mvhd` time of a video in seconds since 1970 in UTC, so
/// that it does not depend on the time zone of the computer. A file with
/// no time of its own has no key.
pub(crate) fn key(
    kind: Kind,
    size: u64,
    exif: Option<&LocalTime>,
    camera: Option<&str>,
    created: Option<i64>,
) -> Option<String> {
    match kind {
        Kind::Photo | Kind::Raw => {
            let kind = if kind == Kind::Raw { "raw" } else { "photo" };
            Some(format!(
                "{kind} {size} {} {}",
                exif?.iso(),
                camera.unwrap_or("")
            ))
        }
        Kind::Video => Some(format!("video {size} {}", created?)),
    }
}

/// Why looking through the photos on disk waits (D49).
#[derive(Clone, Copy, Debug)]
pub(crate) enum Reason {
    /// An import reads and writes the same disks.
    Import,
    /// The system saves power.
    PowerSaver,
    /// Files are renamed: their paths change under it (PLAN.md 4.11).
    Rename,
}

/// Tells the thread looking through the photos on disk to wait or to stop.
#[derive(Debug, Default)]
pub(crate) struct Pause {
    stopped: AtomicBool,
    /// Whether each [`Reason`] holds.
    reasons: Mutex<[bool; 3]>,
    changed: Condvar,
}

impl Pause {
    pub(crate) fn set(&self, reason: Reason, holds: bool) {
        let mut reasons = self.reasons.lock().unwrap_or_else(PoisonError::into_inner);
        reasons[reason as usize] = holds;
        self.changed.notify_all();
    }

    pub(crate) fn stop(&self) {
        let _reasons = self.reasons.lock().unwrap_or_else(PoisonError::into_inner);
        self.stopped.store(true, Ordering::Relaxed);
        self.changed.notify_all();
    }

    /// Waits while a reason holds; `false` once stopped.
    fn go_on(&self) -> bool {
        let mut reasons = self.reasons.lock().unwrap_or_else(PoisonError::into_inner);
        while !self.stopped.load(Ordering::Relaxed) && reasons.contains(&true) {
            reasons = self
                .changed
                .wait(reasons)
                .unwrap_or_else(PoisonError::into_inner);
        }
        !self.stopped.load(Ordering::Relaxed)
    }
}

/// What a pass over the photos on disk did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Tally {
    /// Photos and videos found.
    pub(crate) found: usize,
    /// Of those, the new and changed ones, whose headers were read.
    pub(crate) read: usize,
    /// Those gone from the disk.
    pub(crate) gone: usize,
}

/// Looks through the photos and videos in `folders` and in every
/// destination of an import on a thread of its own, and brings the table
/// of the photos on disk in `database` up to date. `pause` makes it wait
/// or stop. The channel tells how far it got, and when it is over.
pub(crate) fn start(
    database: PathBuf,
    folders: Vec<PathBuf>,
    pause: Arc<Pause>,
) -> async_channel::Receiver<Event> {
    let (sender, receiver) = async_channel::unbounded();
    // `HARVEST_DEBUG_BROWSE_DELAY=20`: debug builds wait as many
    // milliseconds before each file read, so that a pass can be seen and
    // changed under way.
    #[cfg(debug_assertions)]
    let delay = std::env::var("HARVEST_DEBUG_BROWSE_DELAY")
        .ok()
        .and_then(|ms| ms.parse().ok())
        .map(std::time::Duration::from_millis);
    #[cfg(not(debug_assertions))]
    let delay: Option<std::time::Duration> = None;
    let slow = move |_: &Path| {
        if let Some(delay) = delay {
            thread::sleep(delay);
        }
    };
    let spawned = thread::Builder::new()
        .name("on-disk".into())
        .spawn(move || {
            #[cfg(debug_assertions)]
            scan::meeting::before_looking_through();
            let started = Instant::now();
            let result = Database::open(&database).and_then(|mut database| {
                let mut roots: Vec<PathBuf> = database
                    .destinations()?
                    .into_iter()
                    .map(PathBuf::from)
                    .collect();
                roots.extend(folders);
                let progress = |done, estimate| {
                    let _ = sender.send_blocking(Event::Progress { done, estimate });
                };
                look_through(&mut database, &outermost(roots), &pause, &slow, &progress)
            });
            match result {
                Ok(tally) => glib::g_debug!(
                    "harvest",
                    "looked through the photos on disk in {:.1} s: {} found, {} read, {} gone{}",
                    started.elapsed().as_secs_f64(),
                    tally.found,
                    tally.read,
                    tally.gone,
                    if pause.stopped.load(Ordering::Relaxed) {
                        ", stopped"
                    } else {
                        ""
                    }
                ),
                Err(e) => {
                    glib::g_warning!("harvest", "cannot look through the photos on disk: {e}")
                }
            }
            // The window may be gone.
            let _ = sender.send_blocking(Event::Over);
            #[cfg(debug_assertions)]
            scan::meeting::looked_through();
        });
    if let Err(e) = spawned {
        glib::g_warning!("harvest", "cannot look through the photos on disk: {e}");
    }
    receiver
}

/// How far looking through the photos on disk got.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Event {
    /// `done` photos and videos of about `estimate`: those known before
    /// until a root is listed, then those found there.
    Progress {
        done: usize,
        estimate: usize,
    },
    Over,
}

/// How often a pass tells how far it got, in files.
const PROGRESS_EVERY: usize = 50;

/// `roots` without those inside another one.
fn outermost(mut roots: Vec<PathBuf>) -> Vec<PathBuf> {
    roots.sort();
    let mut kept: Vec<PathBuf> = Vec::new();
    for root in roots {
        if !kept.iter().any(|k| root.starts_with(k)) {
            kept.push(root);
        }
    }
    kept
}

/// Brings the photos on disk under `roots` up to date; `before_read` is
/// told of each file whose header is read, and `progress` how many files
/// of about how many are done. A file gone from the disk is taken away
/// only after a whole pass of its root, and not when it was in a folder
/// that could not be read or that the sandbox has no access to.
fn look_through(
    database: &mut Database,
    roots: &[PathBuf],
    pause: &Pause,
    before_read: &dyn Fn(&Path),
    progress: &dyn Fn(usize, usize),
) -> Result<Tally, DbError> {
    let mut tally = Tally::default();
    // The photos known before the pass, of each root.
    let known_before = roots
        .iter()
        .map(|root| {
            root.to_str()
                .map_or_else(|| Ok(HashMap::new()), |text| database.photos_under(text))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let mut estimate: usize = known_before.iter().map(HashMap::len).sum();
    progress(0, estimate);
    for (root, known) in roots.iter().zip(known_before) {
        if root.to_str().is_none() {
            continue;
        }
        if !pause.go_on() {
            break;
        }
        let listing = match scan::list(root, &pause.stopped) {
            Ok(listing) => listing,
            Err(e) => {
                glib::g_debug!("harvest", "cannot look through {}: {e}", root.display());
                continue;
            }
        };
        estimate = estimate.saturating_sub(known.len()) + listing.media.len();
        progress(tally.found, estimate);
        let mut seen = HashSet::new();
        let mut batch: Vec<DiskFile> = Vec::new();
        let mut folder: Option<PathBuf> = None;
        for found in &listing.media {
            // The database keeps paths as text.
            let Some(path) = found.path.to_str() else {
                continue;
            };
            tally.found += 1;
            if tally.found % PROGRESS_EVERY == 0 {
                progress(tally.found, estimate);
            }
            seen.insert(path);
            let mtime_ns = found
                .modified
                .and_then(|time| i64::try_from(scan::nanos_since_epoch(time)).ok());
            if mtime_ns.is_some() && known.get(path) == Some(&(found.size, mtime_ns)) {
                continue;
            }
            // A folder at a time.
            if found.path.parent() != folder.as_deref() {
                database.put_on_disk(&batch)?;
                batch.clear();
                folder = found.path.parent().map(Path::to_owned);
            }
            if !pause.go_on() {
                break;
            }
            before_read(&found.path);
            let head = Head::read(&found.path, found.kind);
            metadata::head::forget(&found.path);
            batch.push(DiskFile {
                path: path.to_owned(),
                size: found.size,
                mtime_ns,
                key: head.key(found.kind, found.size),
                sha1: None,
            });
            tally.read += 1;
        }
        database.put_on_disk(&batch)?;
        if pause.stopped.load(Ordering::Relaxed) {
            break;
        }
        let gone: Vec<(String, Option<i64>)> = known
            .into_iter()
            .filter(|(path, _)| {
                !seen.contains(path.as_str())
                    && !listing
                        .unreadable
                        .iter()
                        .any(|(unreadable, _)| Path::new(path).starts_with(unreadable))
                    && !is_out_of_reach(Path::new(path))
            })
            .map(|(path, (_, mtime_ns))| (path, mtime_ns))
            .collect();
        tally.gone += database.remove_from_disk(&gone)?;
    }
    progress(tally.found, estimate.max(tally.found));
    Ok(tally)
}

/// The sandbox has no access to where the file at `path` was: it has an
/// empty folder of its own there, which does not tell whether the file is
/// on the disk. Where that cannot be told either, the file is not gone.
fn is_out_of_reach(path: &Path) -> bool {
    existing_folder(path).is_none_or(|folder| is_in_sandbox_memory(folder).unwrap_or(true))
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::fs::{self, File, FileTimes};
    use std::io::Read;
    use std::os::unix::fs::OpenOptionsExt;
    use std::time::{Duration, SystemTime};

    use super::*;
    use crate::db::{NewFile, NewImport, Verified};
    use crate::testutil::TestDir;

    const CARD: &str = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/karta/DCIM/100TEST"
    );

    /// The test card copied to `folder` of `dir`: three photos, a RAW and a
    /// video, the last photo without EXIF.
    fn photos(dir: &TestDir, folder: &str) -> PathBuf {
        let to = dir.path().join(folder);
        fs::create_dir_all(&to).unwrap();
        for entry in fs::read_dir(CARD).unwrap() {
            let entry = entry.unwrap();
            fs::copy(entry.path(), to.join(entry.file_name())).unwrap();
        }
        to
    }

    fn database(dir: &TestDir) -> Database {
        Database::open(&dir.path().join("db/harvest.sqlite3")).unwrap()
    }

    fn pass(database: &mut Database, root: &Path) -> Tally {
        look_through(
            database,
            &[root.to_owned()],
            &Pause::default(),
            &|_| {},
            &|_, _| {},
        )
        .unwrap()
    }

    /// The photos on disk, by their paths under `root`.
    fn keys(database: &Database, root: &Path) -> Vec<(String, Option<String>)> {
        database
            .photos_on_disk()
            .unwrap()
            .into_iter()
            .map(|f| {
                let path = Path::new(&f.path).strip_prefix(root).unwrap();
                (path.display().to_string(), f.key)
            })
            .collect()
    }

    /// `folder` and every file and folder under it.
    fn tree(folder: &Path) -> Vec<PathBuf> {
        let mut found = vec![folder.to_owned()];
        for entry in fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                found.extend(tree(&path));
            } else {
                found.push(path);
            }
        }
        found
    }

    /// An old time of access for each of `paths`: a read would make it new.
    fn make_access_old(paths: &[PathBuf]) {
        let now = SystemTime::now();
        let old = FileTimes::new()
            .set_accessed(now - Duration::from_secs(5 * 86_400))
            .set_modified(now - Duration::from_secs(86_400));
        for path in paths {
            File::open(path).unwrap().set_times(old).unwrap();
        }
    }

    /// Each of `paths`: the bytes of a file, the size, mode and three
    /// times, read by the test itself without touching the time of access.
    fn state(paths: &[PathBuf]) -> Vec<String> {
        paths
            .iter()
            .map(|path| {
                let m = fs::metadata(path).unwrap();
                let mut bytes = Vec::new();
                if m.is_file() {
                    File::options()
                        .read(true)
                        .custom_flags(libc::O_NOATIME)
                        .open(path)
                        .unwrap()
                        .read_to_end(&mut bytes)
                        .unwrap();
                }
                format!(
                    "{} {bytes:?} {} {:o} m{}.{} a{}.{} c{}.{}",
                    path.display(),
                    m.size(),
                    m.mode(),
                    m.mtime(),
                    m.mtime_nsec(),
                    m.atime(),
                    m.atime_nsec(),
                    m.ctime(),
                    m.ctime_nsec()
                )
            })
            .collect()
    }

    fn exiv2() -> bool {
        match metadata::init() {
            Ok(()) => true,
            Err(e) => {
                crate::test_env::skip("the photos on disk", &e.to_string());
                false
            }
        }
    }

    #[test]
    fn looking_through_leaves_every_file_and_folder_as_it_was() {
        if !exiv2() {
            return;
        }
        let dir = TestDir::new();
        let root = dir.path().join("Obrazy");
        photos(&dir, "Obrazy/2026/10");
        dir.write("Obrazy/notes.txt", b"x");
        dir.write("Obrazy/.thumbnails/P1.JPG", b"x");
        let paths = tree(&root);
        make_access_old(&paths);
        let before = state(&paths);
        let mut database = database(&dir);
        let tally = pass(&mut database, &root);
        assert_eq!(state(&paths), before);
        assert_eq!(
            tally,
            Tally {
                found: 5,
                read: 5,
                gone: 0
            }
        );
        let keys = keys(&database, &root);
        let kinds: Vec<(&str, Option<&str>)> = keys
            .iter()
            .map(|(path, key)| {
                (
                    path.as_str(),
                    key.as_deref().and_then(|k| k.split(' ').next()),
                )
            })
            .collect();
        // The last photo has only the time of the file.
        assert_eq!(
            kinds,
            [
                ("2026/10/P1000001.JPG", Some("photo")),
                ("2026/10/P1000002.JPG", Some("photo")),
                ("2026/10/P1000002.RW2", Some("raw")),
                ("2026/10/P1000003.MP4", Some("video")),
                ("2026/10/P1000004.JPG", None),
            ]
        );
    }

    #[test]
    fn a_pass_cut_short_goes_on_where_it_stopped() {
        if !exiv2() {
            return;
        }
        let dir = TestDir::new();
        let root = dir.path().join("Obrazy");
        photos(&dir, "Obrazy/a");
        photos(&dir, "Obrazy/b");
        let mut database = database(&dir);
        let pause = Pause::default();
        let read = Cell::new(0);
        let tally = look_through(
            &mut database,
            std::slice::from_ref(&root),
            &pause,
            &|_| {
                read.set(read.get() + 1);
                if read.get() == 7 {
                    pause.stop();
                }
            },
            &|_, _| {},
        )
        .unwrap();
        assert_eq!(tally.read, 7);
        assert_eq!(database.photos_on_disk().unwrap().len(), 7);
        assert_eq!(
            pass(&mut database, &root),
            Tally {
                found: 10,
                read: 3,
                gone: 0
            }
        );
        assert_eq!(database.photos_on_disk().unwrap().len(), 10);
    }

    #[test]
    fn a_pass_tells_how_far_it_got_of_about_how_many() {
        let dir = TestDir::new();
        let root = dir.path().join("Obrazy");
        photos(&dir, "Obrazy/a");
        photos(&dir, "Obrazy/b");
        let mut database = database(&dir);
        let told = std::cell::RefCell::new(Vec::new());
        let pass = |database: &mut Database| {
            told.borrow_mut().clear();
            look_through(
                database,
                std::slice::from_ref(&root),
                &Pause::default(),
                &|_| {},
                &|done, estimate| told.borrow_mut().push((done, estimate)),
            )
            .unwrap();
            told.borrow().clone()
        };
        // Nothing known before: the estimate is what the listing found.
        assert_eq!(pass(&mut database), [(0, 0), (0, 10), (10, 10)]);
        // Then the photos known before, until the listing is done.
        fs::remove_dir_all(dir.path().join("Obrazy/b")).unwrap();
        assert_eq!(pass(&mut database), [(0, 10), (0, 5), (5, 5)]);
    }

    #[test]
    fn a_changed_file_is_read_again_and_one_gone_is_taken_away() {
        if !exiv2() {
            return;
        }
        let dir = TestDir::new();
        let root = dir.path().join("Obrazy");
        let a = photos(&dir, "Obrazy/a");
        let mut database = database(&dir);
        pass(&mut database, &root);
        let first = keys(&database, &root);
        assert_eq!(
            pass(&mut database, &root),
            Tally {
                found: 5,
                read: 0,
                gone: 0
            }
        );

        let mut changed = fs::read(a.join("P1000001.JPG")).unwrap();
        changed.push(0);
        fs::write(a.join("P1000001.JPG"), &changed).unwrap();
        fs::remove_file(a.join("P1000004.JPG")).unwrap();
        fs::create_dir(root.join("b")).unwrap();
        fs::rename(a.join("P1000003.MP4"), root.join("b/P1000003.MP4")).unwrap();
        assert_eq!(
            pass(&mut database, &root),
            Tally {
                found: 4,
                read: 2,
                gone: 2
            }
        );
        let size = changed.len();
        let photo = first[0].1.as_deref().unwrap();
        let (_, rest) = photo.split_once(' ').unwrap();
        let (_, time) = rest.split_once(' ').unwrap();
        assert_eq!(
            keys(&database, &root),
            [
                (
                    "a/P1000001.JPG".to_owned(),
                    Some(format!("photo {size} {time}"))
                ),
                first[1].clone(),
                first[2].clone(),
                ("b/P1000003.MP4".to_owned(), first[3].1.clone()),
            ]
        );
    }

    #[test]
    fn a_file_of_another_size_at_the_same_time_is_read_again() {
        if !exiv2() {
            return;
        }
        let dir = TestDir::new();
        let root = dir.path().join("Obrazy");
        let a = photos(&dir, "Obrazy/a");
        let mut database = database(&dir);
        pass(&mut database, &root);
        let path = a.join("P1000001.JPG");
        let time = fs::metadata(&path).unwrap().modified().unwrap();
        let mut changed = fs::read(&path).unwrap();
        changed.push(0);
        fs::write(&path, &changed).unwrap();
        let file = File::options().write(true).open(&path).unwrap();
        file.set_times(FileTimes::new().set_modified(time)).unwrap();
        assert_eq!(pass(&mut database, &root).read, 1);
    }

    /// Writes down an import that verified the file at `copy`, in `root`,
    /// with the sum `aa`.
    fn verified(database: &mut Database, root: &Path, copy: &Path) {
        imported(database, root, copy, ("P1.JPG", 1000, 0), "aa");
    }

    /// Writes down an import into `root` that verified a file without a
    /// key, of the path, size and time of modification `read`, at `copy`.
    fn imported(
        database: &mut Database,
        root: &Path,
        copy: &Path,
        read: (&str, u64, i64),
        sha1: &str,
    ) {
        let (name, size, mtime_ns) = read;
        let import = NewImport {
            started_at: 1,
            source_kind: "card",
            source_label: "LUMIX".to_owned(),
            source_uuid: None,
            source_path: "/m/LUMIX".to_owned(),
            destination: root.display().to_string(),
            upload: None,
            pattern: "{name}{ext}".to_owned(),
            template: None,
        };
        let id = database
            .plan_import(&import, 0, |_| {
                vec![NewFile {
                    shot: 0,
                    source_path: name.to_owned(),
                    size,
                    mtime_ns,
                    taken: None,
                    shift: 0,
                    camera: None,
                    key: None,
                    target_path: name.to_owned(),
                    session: None,
                }]
            })
            .unwrap();
        let verified = Verified {
            target_path: name,
            copy,
            mtime_ns: super::mtime_ns(&fs::metadata(copy).unwrap()),
            sha1,
            duplicate: false,
            warning: None,
        };
        let file = database.files(id).unwrap()[0].id;
        database.mark_verified(file, &verified).unwrap();
    }

    #[test]
    fn a_sum_from_an_import_stays_while_the_file_does() {
        let dir = TestDir::new();
        let root = dir.path().join("Obrazy");
        let copy = dir.write("Obrazy/P1.JPG", &[7; 1000]);
        let mut database = database(&dir);
        verified(&mut database, &root, &copy);
        let sum = |database: &Database| database.photos_on_disk().unwrap()[0].sha1.clone();
        pass(&mut database, &root);
        assert_eq!(sum(&database).as_deref(), Some("aa"));

        // The same size, another time of modification.
        File::options()
            .write(true)
            .open(&copy)
            .unwrap()
            .set_modified(SystemTime::now() - Duration::from_secs(60))
            .unwrap();
        assert_eq!(pass(&mut database, &root).read, 1);
        assert_eq!(sum(&database), None);
    }

    /// A disk mounted in a folder of the pictures is not mounted at a start:
    /// its folder is there, empty. The sums of its copies from the imports
    /// stay, and the gate takes the copies for theirs once it is back.
    #[test]
    fn the_sums_of_copies_on_a_disk_not_mounted_stay() {
        let dir = TestDir::new();
        let root = dir.path().join("Obrazy");
        let copy = dir.write("Obrazy/NAS/P1.JPG", &[7; 1000]);
        let mut database = database(&dir);
        verified(&mut database, &root.join("NAS"), &copy);
        let sum = |database: &Database| {
            let photos = database.photos_on_disk().unwrap();
            photos.first().map(|photo| photo.sha1.clone())
        };
        pass(&mut database, &root);
        // Not mounted: an empty folder in its place.
        let away = dir.path().join("away");
        fs::rename(root.join("NAS"), &away).unwrap();
        fs::create_dir(root.join("NAS")).unwrap();
        assert_eq!(pass(&mut database, &root).gone, 0);
        // Mounted again.
        fs::remove_dir(root.join("NAS")).unwrap();
        fs::rename(&away, root.join("NAS")).unwrap();
        pass(&mut database, &root);
        assert_eq!(sum(&database), Some(Some("aa".to_owned())));
        let import = database.latest_import().unwrap().unwrap();
        let card = database.card_import(import, None).unwrap();
        assert!(card.files[0].copy_mtime_ns.is_some());
    }

    /// The access to the folder was taken away: the sandbox has an empty
    /// one in its memory there, and says nothing of the files on the disk.
    #[test]
    #[ignore = "needs a root in memory: tests/sandbox-memory.sh"]
    fn the_sums_stay_with_an_empty_folder_in_the_memory_of_a_sandbox() {
        let dir = TestDir::new();
        let root = dir.path().join("Obrazy");
        let copy = dir.write("Obrazy/P1.JPG", &[7; 1000]);
        let time = fs::metadata(&copy).unwrap().modified().unwrap();
        let mut database = database(&dir);
        verified(&mut database, &root, &copy);
        let known = database.photos_on_disk().unwrap();
        fs::remove_file(&copy).unwrap();
        assert_eq!(pass(&mut database, &root).gone, 0);
        assert_eq!(database.photos_on_disk().unwrap(), known);

        // With the access back the copy is there, with its sum.
        dir.write("Obrazy/P1.JPG", &[7; 1000]);
        let file = File::options().write(true).open(&copy).unwrap();
        file.set_modified(time).unwrap();
        assert_eq!(pass(&mut database, &root).read, 0);
        assert_eq!(database.photos_on_disk().unwrap(), known);
    }

    #[test]
    fn a_folder_that_cannot_be_read_keeps_its_photos() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TestDir::new();
        let root = dir.path().join("Obrazy");
        dir.write("Obrazy/a/P1.JPG", b"x");
        dir.write("Obrazy/b/P2.JPG", b"y");
        let mut database = database(&dir);
        pass(&mut database, &root);
        let locked = root.join("b");
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
        let tally = pass(&mut database, &root);
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
        // Root reads anything.
        assert_eq!(tally.gone, 0);
        assert_eq!(database.photos_on_disk().unwrap().len(), 2);

        // A folder gone, as a disk not mounted, takes nothing away.
        fs::rename(&root, dir.path().join("elsewhere")).unwrap();
        assert_eq!(pass(&mut database, &root), Tally::default());
        assert_eq!(database.photos_on_disk().unwrap().len(), 2);
    }

    #[test]
    fn a_file_of_a_source_is_told_by_its_key_and_the_size_of_its_copy() {
        if !exiv2() {
            return;
        }
        let dir = TestDir::new();
        let root = dir.path().join("Obrazy");
        let copies = photos(&dir, "Obrazy/2026");
        let mut database = database(&dir);
        pass(&mut database, &root);
        // One copy gone, one of another size now, one left as it was.
        fs::remove_file(copies.join("P1000002.RW2")).unwrap();
        let mut longer = fs::read(copies.join("P1000003.MP4")).unwrap();
        longer.push(0);
        fs::write(copies.join("P1000003.MP4"), longer).unwrap();

        let card = photos(&dir, "card");
        let events = scan::start(card.clone(), None, Arc::new(AtomicBool::new(false)));
        let mut files = loop {
            if let scan::Event::Finished(contents) = events.recv_blocking().unwrap() {
                break contents.unwrap().files;
            }
        };
        files.sort_by(|a, b| a.path.cmp(&b.path));
        recognize(&database, &mut files, &AtomicBool::new(false)).unwrap();
        let copy = |name: &str| copies.join(name);
        assert_eq!(
            files.iter().map(|f| f.on_disk.clone()).collect::<Vec<_>>(),
            [
                OnDisk::There(copy("P1000001.JPG")),
                OnDisk::There(copy("P1000002.JPG")),
                OnDisk::Gone(copy("P1000002.RW2")),
                OnDisk::Gone(copy("P1000003.MP4")),
                // No time of its own, no key.
                OnDisk::New,
            ]
        );
    }

    /// An import marks each file it verified, one without a key too, which
    /// is not looked for by that: its copy is.
    #[test]
    fn a_file_without_a_key_has_its_copy_while_that_is_in_place() {
        if !exiv2() {
            return;
        }
        let dir = TestDir::new();
        let copies = photos(&dir, "Obrazy/2026");
        let database = database(&dir);
        let copy = copies.join("P1000004.JPG");
        let card = photos(&dir, "card");
        let events = scan::start(card, None, Arc::new(AtomicBool::new(false)));
        let mut files = loop {
            if let scan::Event::Finished(contents) = events.recv_blocking().unwrap() {
                break contents.unwrap().files;
            }
        };
        files.retain(|file| file.key.is_none());
        assert_eq!(files.len(), 1);
        files[0].on_disk = OnDisk::There(copy.clone());
        recognize(&database, &mut files, &AtomicBool::new(false)).unwrap();
        assert_eq!(files[0].on_disk, OnDisk::There(copy.clone()));
        fs::remove_file(&copy).unwrap();
        recognize(&database, &mut files, &AtomicBool::new(false)).unwrap();
        assert_eq!(files[0].on_disk, OnDisk::Gone(copy));
    }

    /// The files of a scan of `folder` without a key.
    fn without_key(folder: PathBuf) -> Vec<MediaFile> {
        let events = scan::start(folder, None, Arc::new(AtomicBool::new(false)));
        let mut files = loop {
            if let scan::Event::Finished(contents) = events.recv_blocking().unwrap() {
                break contents.unwrap().files;
            }
        };
        files.retain(|file| file.key.is_none());
        files.sort_by(|a, b| a.path.cmp(&b.path));
        files
    }

    fn sha1_of(bytes: &[u8]) -> String {
        use sha1::Digest;
        let sum = sha1::Sha1::digest(bytes);
        sum.iter().map(|b| format!("{b:02x}")).collect()
    }

    /// `A.JPG` of `card`, without a key, imported to `copy`.
    fn copy_of(database: &mut Database, card: &Path, copy: &Path) {
        let source = card.join("A.JPG");
        let bytes = fs::read(&source).unwrap();
        fs::create_dir_all(copy.parent().unwrap()).unwrap();
        fs::write(copy, &bytes).unwrap();
        let mtime_ns = mtime_ns(&fs::metadata(&source).unwrap()).unwrap();
        let read = ("A.JPG", bytes.len() as u64, mtime_ns);
        imported(
            database,
            copy.parent().unwrap(),
            copy,
            read,
            &sha1_of(&bytes),
        );
    }

    /// A photo or a video with no time of its own is known by its size and
    /// its contents, wherever it is now and whatever its time (D105).
    #[test]
    fn a_file_without_a_key_is_told_by_its_contents() {
        let dir = TestDir::new();
        let mut database = database(&dir);
        dir.write("card/A.JPG", b"one picture");
        let card = dir.path().join("card");
        let copy = dir.path().join("Obrazy/A.JPG");
        copy_of(&mut database, &card, &copy);
        // Another card: the same contents under another name and time, others
        // of the same size, and a file of a size no copy has.
        dir.write("other/B.JPG", b"one picture");
        dir.write("other/C.JPG", b"two picture");
        dir.write("other/D.JPG", b"a third picture");
        let mut files = without_key(dir.path().join("other"));
        let recognized = |files: &mut Vec<MediaFile>| {
            recognize(&database, files, &AtomicBool::new(false)).unwrap();
            files.iter().map(|f| f.on_disk.clone()).collect::<Vec<_>>()
        };
        assert_eq!(
            recognized(&mut files),
            [OnDisk::There(copy.clone()), OnDisk::New, OnDisk::New]
        );
        // The copy gone: told so, as of a file with a key.
        fs::remove_file(&copy).unwrap();
        assert_eq!(
            recognized(&mut files),
            [OnDisk::Gone(copy), OnDisk::New, OnDisk::New]
        );
    }

    /// The contents are read only when a copy has the size of the file, and
    /// an import has not read this very file before.
    #[test]
    fn only_a_file_of_the_size_of_a_copy_is_read_for_its_sum() {
        let dir = TestDir::new();
        let mut database = database(&dir);
        dir.write("card/A.JPG", b"one picture");
        let card = dir.path().join("card");
        let copy = dir.path().join("Obrazy/A.JPG");
        copy_of(&mut database, &card, &copy);
        dir.write("other/B.JPG", b"one picture");
        dir.write("other/D.JPG", b"a third picture");
        let mut files = without_key(card.clone());
        files.extend(without_key(dir.path().join("other")));
        // From here on a read fails: what is still told was not read.
        fs::remove_file(card.join("A.JPG")).unwrap();
        fs::remove_file(dir.path().join("other/B.JPG")).unwrap();
        recognize(&database, &mut files, &AtomicBool::new(false)).unwrap();
        assert_eq!(files[0].on_disk, OnDisk::There(copy.clone()));
        assert_eq!(files[1].on_disk, OnDisk::New);
        let sums = Sums::of(&database).unwrap();
        assert!(sums.copies.contains_key(&files[1].size));
        assert!(!sums.copies.contains_key(&files[2].size));
        // Changed since: the sum of the import is not that of this file.
        dir.write("card/A.JPG", b"two picture");
        File::open(card.join("A.JPG"))
            .unwrap()
            .set_modified(SystemTime::now() + Duration::from_secs(10))
            .unwrap();
        let mut changed = without_key(card);
        recognize(&database, &mut changed, &AtomicBool::new(false)).unwrap();
        assert_eq!(changed[0].on_disk, OnDisk::New);
    }

    /// A copy moved and linked back is the copy, for what is on the card
    /// and for the pass over the disk.
    #[test]
    fn a_link_in_the_place_of_a_copy_is_the_copy() {
        if !exiv2() {
            return;
        }
        let dir = TestDir::new();
        let root = dir.path().join("Obrazy");
        let copies = photos(&dir, "Obrazy/2026");
        let mut database = database(&dir);
        pass(&mut database, &root);
        let moved = dir.path().join("moved.JPG");
        fs::rename(copies.join("P1000001.JPG"), &moved).unwrap();
        std::os::unix::fs::symlink(&moved, copies.join("P1000001.JPG")).unwrap();
        let card = photos(&dir, "card");
        let events = scan::start(card.clone(), None, Arc::new(AtomicBool::new(false)));
        let mut files = loop {
            if let scan::Event::Finished(contents) = events.recv_blocking().unwrap() {
                break contents.unwrap().files;
            }
        };
        files.sort_by(|a, b| a.path.cmp(&b.path));
        recognize(&database, &mut files, &AtomicBool::new(false)).unwrap();
        assert_eq!(files[0].on_disk, OnDisk::There(copies.join("P1000001.JPG")));
        let tally = pass(&mut database, &root);
        assert_eq!((tally.read, tally.gone), (0, 0), "{tally:?}");
        let link = copies.join("P1000001.JPG").display().to_string();
        let on_disk = database.photos_on_disk().unwrap();
        assert!(on_disk.iter().any(|f| f.path == link));
    }

    #[test]
    fn a_folder_inside_another_is_looked_through_once() {
        let roots = [
            "/h/Obrazy/Hel",
            "/h/Obrazy",
            "/mnt/nas",
            "/h/Obrazy2",
            "/h/Obrazy",
        ];
        assert_eq!(
            outermost(roots.iter().map(PathBuf::from).collect()),
            ["/h/Obrazy", "/h/Obrazy2", "/mnt/nas"].map(PathBuf::from)
        );
    }

    #[test]
    fn a_pause_holds_the_pass_until_it_is_lifted_or_stopped() {
        let pause = Arc::new(Pause::default());
        let wait = || {
            let pause = pause.clone();
            thread::spawn(move || pause.go_on())
        };
        let a_while = || thread::sleep(Duration::from_millis(50));
        pause.set(Reason::Import, true);
        let waiting = wait();
        a_while();
        assert!(!waiting.is_finished());
        pause.set(Reason::PowerSaver, true);
        pause.set(Reason::Import, false);
        a_while();
        assert!(!waiting.is_finished());
        pause.set(Reason::PowerSaver, false);
        assert!(waiting.join().unwrap());

        pause.set(Reason::Import, true);
        let waiting = wait();
        a_while();
        pause.stop();
        assert!(!waiting.join().unwrap());
        assert!(!pause.go_on());
    }

    #[test]
    fn a_key_has_the_kind_the_size_and_the_own_time_of_a_file() {
        let time = LocalTime::from_exif("2026:10:07 20:03:04", Some("832")).unwrap();
        assert_eq!(
            key(Kind::Photo, 4012, Some(&time), Some("DC-S5M2"), None).as_deref(),
            Some("photo 4012 2026-10-07 20:03:04.832 DC-S5M2")
        );
        assert_eq!(
            key(Kind::Raw, 4012, Some(&time), None, None).as_deref(),
            Some("raw 4012 2026-10-07 20:03:04.832 ")
        );
        assert_eq!(key(Kind::Photo, 4012, None, Some("DC-S5M2"), None), None);
        assert_eq!(
            key(Kind::Video, 9000, None, None, Some(1_791_538_633)).as_deref(),
            Some("video 9000 1791538633")
        );
        assert_eq!(key(Kind::Video, 9000, Some(&time), None, None), None);
    }
}
