// SPDX-License-Identifier: GPL-3.0-or-later

//! An import as a whole (PLAN.md 4.5, D33–D40): the checks before the
//! first read, the plan in the database, the copying and the check of
//! completeness at the end. It knows nothing of windows.
//!
//! The copying has two stages on two threads, so that the check of file k
//! runs while file k + 1 comes from the card: the card is read one file at
//! a time, and at most [`QUEUE`] files wait between the stages. The second
//! stage alone writes to the database.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use crate::copy::{self, CopyError, Fs, Part, Source};
use crate::db::{
    Database, DbError, FileRecord, FileState, ImportState, NewFile, NewImport, Unfinished,
    UploadTo, Verified,
};
use crate::on_disk::{self, OnDisk};
use crate::pattern::{Fields, Pattern, PatternError, Reserved};
use crate::scan::{self, Kind, MediaFile};
use crate::sidecar::{self, Template};
use crate::source_file;
use gtk::glib;

/// The least room left on the disk after an import (D36).
const MIN_MARGIN: u64 = 100_000_000;

/// The largest file FAT can hold.
const FAT_MAX_FILE: u64 = 0xFFFF_FFFF;

/// The files waiting between the two stages.
const QUEUE: usize = 2;

/// Errors of reading a card that answers, one file after another, that
/// stop an import instead of failing more files; a file that failed to be
/// read before is not counted (D43).
const READ_ERRORS_IN_A_ROW: usize = 3;

/// Errors of writing to the destination of the same kind, one file after
/// another, that stop an import instead of failing more files: the
/// destination refuses them all, and finishing copies them once it takes
/// them again. A file system mounted read-only stops it at the first.
const WRITE_ERRORS_IN_A_ROW: usize = 3;

/// How often the window hears of the bytes read.
const REPORT_EVERY: Duration = Duration::from_millis(100);

/// What the log says of a file with a problem; the summary reads it.
pub(crate) const ISSUE_EMPTY: &str = "empty";
/// A file whose name is not in UTF-8: named before the start, not copied.
pub(crate) const ISSUE_NAME: &str = "name";
pub(crate) const ISSUE_TIME: &str = "time_not_kept";
pub(crate) const ISSUE_CHANGED: &str = "source_changed";
pub(crate) const ISSUE_ABANDONED: &str = "abandoned";
pub(crate) const ISSUE_NO_SPACE: &str = "no_space";
pub(crate) const ISSUE_MISMATCH: &str = "mismatch";
pub(crate) const ISSUE_TARGET_EXISTS: &str = "target_exists";
pub(crate) const ISSUE_CANNOT_KEEP: &str = "cannot_keep_files";

/// The problems that trying a file again would not change: the summary
/// and the list of imports in the Log (`Database::imports`) try again the
/// files that failed for any other reason (D51).
pub(crate) const NOT_TRIED_AGAIN: [&str; 4] =
    [ISSUE_EMPTY, ISSUE_NAME, ISSUE_CHANGED, ISSUE_ABANDONED];

/// A file the card did not give, to try again (D43); the error follows.
const ISSUE_READ: &str = "source: ";

/// A file the card did not give twice: an error for good.
const ISSUE_UNREADABLE: &str = "unreadable: ";

/// The file failed to be read and is to be tried again.
fn to_try_again(record: &FileRecord) -> bool {
    record.state == FileState::Error
        && record
            .error
            .as_deref()
            .is_some_and(|e| e.starts_with(ISSUE_READ))
}

/// The card did not give the file at an earlier try either.
fn unread_before(record: &FileRecord) -> bool {
    record
        .error
        .as_deref()
        .is_some_and(|e| e.starts_with(ISSUE_READ) || e.starts_with(ISSUE_UNREADABLE))
}

/// What a file left to be copied failed with before; a sidecar to be
/// written is no failure of it.
fn earlier_failure(record: &FileRecord) -> Option<&str> {
    record
        .error
        .as_deref()
        .filter(|e| !e.starts_with("sidecar"))
}

/// The file is among those that could not be copied, which the Log tries
/// again: not empty, left out as the card changed or left when the import
/// was ended (D51).
fn failed(record: &FileRecord) -> bool {
    record.state == FileState::Error
        && !record
            .error
            .as_deref()
            .is_some_and(|e| NOT_TRIED_AGAIN.contains(&e))
}

/// The error for good of a file that failed to be read again.
fn unreadable(issue: &str) -> String {
    format!(
        "{ISSUE_UNREADABLE}{}",
        issue.strip_prefix(ISSUE_READ).unwrap_or(issue)
    )
}

/// A time on FAT may come back moved by the zone of the computer: whole
/// quarters of an hour, up to this far (D40).
const LARGEST_ZONE_NS: u64 = 14 * 3600 * 1_000_000_000;
const QUARTER_NS: u64 = 900 * 1_000_000_000;

/// The bytes that must be free for an import of `size` bytes (D36): all of
/// it and 1% of it, at least 100 MB.
pub(crate) fn space_needed(size: u64) -> u64 {
    size.saturating_add((size / 100).max(MIN_MARGIN))
}

/// Where an import comes from.
#[derive(Clone, Debug)]
pub(crate) struct SourceFacts {
    /// `card` or `folder`.
    pub(crate) kind: &'static str,
    pub(crate) label: String,
    pub(crate) uuid: Option<String>,
    /// The folder the paths of the files are relative to in the database.
    pub(crate) path: PathBuf,
}

/// A shot to import: one file, or those that go together, such as a JPEG and
/// its RAW file.
#[derive(Clone, Debug)]
pub(crate) struct ShotRequest {
    pub(crate) files: Vec<MediaFile>,
    /// The name of its session; may be empty.
    pub(crate) session: String,
}

/// What the import panel asks for.
#[derive(Clone, Debug)]
pub(crate) struct Request {
    pub(crate) source: SourceFacts,
    pub(crate) destination: PathBuf,
    pub(crate) pattern: String,
    /// The pattern of the videos, when they have one of their own.
    pub(crate) video_pattern: Option<String>,
    pub(crate) shots: Vec<ShotRequest>,
    /// The digits of `{counter}`.
    pub(crate) digits: usize,
    /// The values of `{type}`.
    pub(crate) photos: String,
    pub(crate) videos: String,
    /// The template of metadata for the sidecars of the photos.
    pub(crate) template: Option<Template>,
    /// Where the files are uploaded to (D52).
    pub(crate) upload: Option<UploadTo>,
}

/// Why an import does not start.
#[derive(Debug)]
pub(crate) enum Refused {
    Pattern(PatternError),
    /// The pattern has `{session}` and this many shots have no name.
    SessionsWithoutName(usize),
    NoSpace {
        needed: u64,
        free: u64,
    },
    /// The destination is FAT and these files do not fit in a file of it.
    TooLargeForFat(Vec<String>),
    /// The destination can refuse to replace a file in no way (D39).
    CannotKeepFiles,
    /// The sandbox has no access to this destination: what is there is only
    /// in its memory.
    NoAccess(PathBuf),
    Destination(io::Error),
}

/// The pattern of the photos, RAW files with them, and that of the videos
/// when they have one of their own (PLAN.md 4.4).
#[derive(Clone, Debug)]
pub(crate) struct Patterns {
    photos: Pattern,
    videos: Option<Pattern>,
}

impl Patterns {
    pub(crate) fn parse(photos: &str, videos: Option<&str>) -> Result<Self, PatternError> {
        Ok(Self {
            photos: Pattern::parse(photos)?,
            videos: videos.map(Pattern::parse).transpose()?,
        })
    }

    /// The pattern of a file of `kind`.
    pub(crate) fn of(&self, kind: Kind) -> &Pattern {
        match (kind, &self.videos) {
            (Kind::Video, Some(videos)) => videos,
            _ => &self.photos,
        }
    }
}

impl ShotRequest {
    /// The pattern of its files: that of the first, the photo of a Live Photo.
    fn pattern<'a>(&self, patterns: &'a Patterns) -> &'a Pattern {
        patterns.of(self.files.first().map_or(Kind::Photo, |f| f.kind))
    }
}

/// The folder nearest to `path` that exists: `path` itself, or what it
/// will be made in.
pub(crate) fn existing_folder(path: &Path) -> Option<&Path> {
    path.ancestors().find(|p| p.is_dir())
}

/// The [`existing_folder`] of `destination`, where copies last: one that is
/// only in the memory of the sandbox is a folder it has no access to.
fn lasting_folder(destination: &Path) -> Result<&Path, Refused> {
    let folder = existing_folder(destination)
        .ok_or_else(|| Refused::Destination(io::Error::from_raw_os_error(libc::ENOENT)))?;
    if copy::is_in_sandbox_memory(folder).map_err(Refused::Destination)? {
        return Err(Refused::NoAccess(destination.to_owned()));
    }
    Ok(folder)
}

fn all_files(request: &Request) -> impl Iterator<Item = &MediaFile> {
    request.shots.iter().flat_map(|s| &s.files)
}

/// The checks before the first read of the card (PLAN.md 4.3, 4.5, D36,
/// D39).
pub(crate) fn check<F: Fs>(fs: &F, request: &Request) -> Result<Patterns, Refused> {
    let patterns = Patterns::parse(&request.pattern, request.video_pattern.as_deref())
        .map_err(Refused::Pattern)?;
    let unnamed = request
        .shots
        .iter()
        .filter(|s| s.pattern(&patterns).uses_session() && s.session.trim().is_empty())
        .count();
    if unnamed > 0 {
        return Err(Refused::SessionsWithoutName(unnamed));
    }
    let folder = lasting_folder(&request.destination)?;
    let to_write = to_write(&patterns, request);
    // Both checks make files of their own there: not for an import that is
    // going to find everything in place and write nothing.
    let writes = !to_write.is_empty();
    let large: Vec<String> = all_files(request)
        .filter(|f| f.size > FAT_MAX_FILE)
        .map(|f| f.name.clone())
        .collect();
    let keeps = |folder| fs.keeps_large_files(folder).map_err(Refused::Destination);
    if writes && !large.is_empty() && !keeps(folder)? {
        return Err(Refused::TooLargeForFat(large));
    }
    if writes {
        // Those in place take no room (D92).
        let size: u64 = to_write.iter().map(|f| f.size).sum();
        let needed = space_needed(size);
        let free = fs.free_space(folder).map_err(Refused::Destination)?;
        if free < needed {
            return Err(Refused::NoSpace { needed, free });
        }
        copy::check_keeps_files(fs, folder).map_err(|e| match e {
            CopyError::CannotKeepFiles => Refused::CannotKeepFiles,
            other => Refused::Destination(other.system_error()),
        })?;
    }
    Ok(patterns)
}

/// The names of `files` of 0 bytes, usually a sign of a damaged card: a
/// warning before the start, and they are not copied.
pub(crate) fn empty_files<'a>(files: impl Iterator<Item = &'a MediaFile>) -> Vec<String> {
    files
        .filter(|f| f.size == 0)
        .map(|f| f.name.clone())
        .collect()
}

/// The names of `files` whose names are not in UTF-8, with replacement
/// characters: named before the start, and not copied, as the database
/// keeps paths as text.
pub(crate) fn badly_named_files<'a>(files: impl Iterator<Item = &'a MediaFile>) -> Vec<String> {
    files
        .filter(|f| f.path.to_str().is_none())
        .map(|f| f.name.clone())
        .collect()
}

/// The files of `request` without a file of their size at their path: all
/// of those of a pattern with a counter, which gives new paths.
fn to_write<'a>(patterns: &Patterns, request: &'a Request) -> Vec<&'a MediaFile> {
    let mut files = Vec::new();
    for shot in &request.shots {
        let pattern = shot.pattern(patterns);
        let paths = shot_paths(pattern, request, shot, 0);
        files.extend(shot.files.iter().zip(paths).filter_map(|(file, path)| {
            let write = pattern.uses_counter()
                || !same_size_file(&request.destination.join(path), file.size);
            write.then_some(file)
        }));
    }
    files
}

/// The paths of the files of `shot` in `request`, with the number
/// `counter`. The video of a Live Photo, after its photo, takes the name
/// of the photo with its own extension (D97).
fn shot_paths(
    pattern: &Pattern,
    request: &Request,
    shot: &ShotRequest,
    counter: u64,
) -> Vec<PathBuf> {
    let path = |file: &MediaFile| planned_path(pattern, request, file, &shot.session, counter);
    match shot.files.as_slice() {
        [photo, video] if photo.kind == Kind::Photo && video.kind == Kind::Video => {
            let mut named = photo.clone();
            if let Some(ext) = video.path.extension() {
                named.path.set_extension(ext);
            }
            vec![path(photo), path(&named)]
        }
        files => files.iter().map(path).collect(),
    }
}

/// The path of `file` in `request`, with the number `counter`.
fn planned_path(
    pattern: &Pattern,
    request: &Request,
    file: &MediaFile,
    session: &str,
    counter: u64,
) -> PathBuf {
    let kind = match file.kind {
        Kind::Photo | Kind::Raw => &request.photos,
        Kind::Video => &request.videos,
    };
    target_path(pattern, file, session, counter, request.digits, kind)
}

/// The path `pattern` gives `file`.
pub(crate) fn target_path(
    pattern: &Pattern,
    file: &MediaFile,
    session: &str,
    counter: u64,
    digits: usize,
    kind: &str,
) -> PathBuf {
    let stem = file.path.file_stem().map(|s| s.to_string_lossy());
    let ext = file
        .path
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()));
    pattern.render(&Fields {
        time: file.taken.as_ref().map(|t| &t.time),
        session,
        camera: file.camera.as_deref().unwrap_or(""),
        name: stem.as_deref().unwrap_or(""),
        ext: ext.as_deref().unwrap_or(""),
        counter,
        digits,
        kind,
        folder: (file.path.parent())
            .and_then(Path::file_name)
            .and_then(|name| name.to_str())
            .unwrap_or_default(),
        exif: None,
    })
}

/// A different file is at `path`: it has another size. One of the same size
/// may be this very file, which the sums tell when it is copied (D37).
fn holds_other_file(path: &Path, size: u64) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| !m.is_file() || m.len() != size)
}

/// A pair with one file on disk (D46): that file goes to its copy and
/// the other next to it, under the base name of the copy.
struct Beside {
    /// The file of the pair on disk.
    on_disk: usize,
    /// Its copy, relative to the destination.
    copy: PathBuf,
    /// The other file next to the copy, unless another file has that name:
    /// then it goes where the pattern says.
    next_to: Option<PathBuf>,
}

/// Where the files of `shot` go when it is a pair with one file on disk
/// (D46). Of the copies with its key, in place, the first by path under
/// the destination is the one; without such a copy both files go where
/// the pattern says.
fn beside_copy(
    database: &Database,
    request: &Request,
    pattern: &Pattern,
    shot: &ShotRequest,
) -> Result<Option<Beside>, DbError> {
    let [first, second] = shot.files.as_slice() else {
        return Ok(None);
    };
    let copies = |file: &MediaFile| -> Result<Vec<PathBuf>, DbError> {
        let Some(key) = &file.key else {
            return Ok(Vec::new());
        };
        Ok(database
            .copies_of(key)?
            .into_iter()
            .map(PathBuf::from)
            .filter(|copy| on_disk::in_place(copy, file.size))
            .collect())
    };
    let (on_disk, copies, missing) = match (copies(first)?, copies(second)?) {
        (found, none) if none.is_empty() => (0, found, second),
        (none, found) if none.is_empty() => (1, found, first),
        _ => return Ok(None),
    };
    let Some(copy) = copies
        .iter()
        .find_map(|copy| copy.strip_prefix(&request.destination).ok())
    else {
        return Ok(None);
    };
    // The extension as the pattern writes it.
    let planned = planned_path(pattern, request, missing, &shot.session, 0);
    let next_to = planned
        .extension()
        .or_else(|| missing.path.extension())
        .map(|ext| copy.with_extension(ext))
        .filter(|path| !holds_other_file(&request.destination.join(path), missing.size));
    Ok(Some(Beside {
        on_disk,
        copy: copy.to_owned(),
        next_to,
    }))
}

/// Writes down the import, with the path of each file and the numbers of
/// the counter it takes, in one transaction (D35). Both files of a pair
/// share a number and a suffix; a pair with one file on disk goes next to
/// its copy (D46).
pub(crate) fn plan(
    database: &mut Database,
    request: &Request,
    patterns: &Patterns,
    now: i64,
) -> Result<i64, DbError> {
    let counted = |shot: &ShotRequest| shot.pattern(patterns).uses_counter();
    let numbers = request.shots.iter().filter(|s| counted(s)).count() as u64;
    // The positions of the files whose names are not in UTF-8, in the order
    // of the plan.
    let badly_named: HashSet<u64> = all_files(request)
        .enumerate()
        .filter(|(_, f)| f.path.to_str().is_none())
        .map(|(i, _)| i as u64)
        .collect();
    let import = NewImport {
        started_at: now,
        source_kind: request.source.kind,
        source_label: request.source.label.clone(),
        source_uuid: request.source.uuid.clone(),
        source_path: request.source.path.to_string_lossy().into_owned(),
        destination: request.destination.to_string_lossy().into_owned(),
        pattern: request.pattern.clone(),
        template: request.template.as_ref().map(Template::stored),
        upload: request.upload.clone(),
    };
    let beside = request
        .shots
        .iter()
        .map(|shot| beside_copy(database, request, shot.pattern(patterns), shot))
        .collect::<Result<Vec<_>, _>>()?;
    let id = database.plan_import(&import, numbers, |first| {
        let mut reserved = Reserved::default();
        let mut files = Vec::new();
        let mut next = first;
        for (shot, request_shot) in request.shots.iter().enumerate() {
            let counter = next;
            if counted(request_shot) {
                next += 1;
            }
            let pattern = request_shot.pattern(patterns);
            let mut paths = shot_paths(pattern, request, request_shot, counter);
            if let Some(beside) = &beside[shot] {
                paths[beside.on_disk].clone_from(&beside.copy);
                if let Some(next_to) = &beside.next_to {
                    paths[1 - beside.on_disk].clone_from(next_to);
                }
            }
            let sizes: Vec<(PathBuf, u64)> = paths
                .iter()
                .cloned()
                .zip(request_shot.files.iter().map(|f| f.size))
                .collect();
            // A suffix keeps its position in the name, so a candidate is
            // told by its folder and extension.
            let blocked = |candidate: &Path| {
                let size = sizes
                    .iter()
                    .find(|(path, _)| {
                        path.parent() == candidate.parent()
                            && path.extension() == candidate.extension()
                    })
                    .map_or(0, |(_, size)| *size);
                holds_other_file(&request.destination.join(candidate), size)
            };
            let targets = match &beside[shot] {
                // Each on its own: a suffix for the one would move the copy
                // of the other.
                Some(beside) => {
                    let on_disk = beside.on_disk;
                    let missing = 1 - on_disk;
                    let mut targets = vec![PathBuf::new(); 2];
                    [targets[on_disk]] = reserved
                        .reserve(&paths[on_disk..=on_disk], |_| false)
                        .try_into()
                        .expect("one path");
                    [targets[missing]] = reserved
                        .reserve(&paths[missing..=missing], blocked)
                        .try_into()
                        .expect("one path");
                    targets
                }
                None => reserved.reserve(&paths, blocked),
            };
            for (file, target) in request_shot.files.iter().zip(targets) {
                let relative = file
                    .path
                    .strip_prefix(&request.source.path)
                    .unwrap_or(&file.path);
                files.push(NewFile {
                    shot: shot as u64,
                    source_path: relative.to_string_lossy().into_owned(),
                    size: file.size,
                    mtime_ns: file
                        .mtime_ns
                        .clamp(i128::from(i64::MIN), i128::from(i64::MAX))
                        as i64,
                    taken: file.taken.as_ref().map(|t| t.camera_time().iso()),
                    shift: file
                        .taken
                        .as_ref()
                        .and_then(|t| t.shift.as_ref())
                        .map_or(0, |s| s.by),
                    camera: file.camera.clone(),
                    key: file.key.clone(),
                    target_path: target.to_string_lossy().into_owned(),
                    session: Some(request_shot.session.clone()).filter(|s| !s.is_empty()),
                });
            }
        }
        files
    })?;
    if !badly_named.is_empty() {
        for record in database.files(id)? {
            if badly_named.contains(&record.position) {
                database.mark_error(record.id, ISSUE_NAME)?;
            }
        }
    }
    Ok(id)
}

/// The files of `files`, in the source at `source`, that the import of
/// `records` verified are on disk now, at their copies under `destination`,
/// as a scan would find them (D46); a file that failed stays as it was.
/// The paths of those files.
pub(crate) fn note_copies(
    files: &mut [MediaFile],
    source: &Path,
    destination: &Path,
    records: &[FileRecord],
) -> HashSet<PathBuf> {
    let copies: HashMap<PathBuf, PathBuf> = records
        .iter()
        .filter(|r| r.state.has_copy())
        .map(|r| {
            (
                source.join(&r.source_path),
                destination.join(&r.target_path),
            )
        })
        .collect();
    let mut noted = HashSet::new();
    for file in files {
        if let Some(copy) = copies.get(&file.path) {
            file.on_disk = OnDisk::There(copy.clone());
            noted.insert(file.path.clone());
        }
    }
    noted
}

/// How an import goes, for the window.
#[derive(Debug)]
pub(crate) enum Event {
    /// It did not start.
    Refused(Refused),
    /// It stopped on an error of its database.
    Failed(DbError),
    /// It starts, with all the files of its plan.
    Started {
        files: Vec<FileRecord>,
    },
    /// The bytes read from the card so far.
    Bytes(u64),
    /// A file has its verified copy; the database has where and its sum.
    Done {
        position: u64,
        /// The copy, on the disk.
        copy: PathBuf,
    },
    /// A file failed; the database has why.
    Error,
    Finished {
        import: i64,
        outcome: Outcome,
    },
}

/// Where the events of a run go.
pub(crate) type Report<'a> = &'a (dyn Fn(Event) + Sync);

/// What an import did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Outcome {
    /// Interrupted with files left, which a resume finishes.
    pub(crate) interrupted: bool,
    /// Files with a verified copy, duplicates among them.
    pub(crate) verified: usize,
    /// Of those, files that were at the destination already.
    pub(crate) duplicates: usize,
    pub(crate) errors: usize,
    /// Left to copy.
    pub(crate) pending: usize,
    /// Copies that are good but with something not right, such as a time
    /// the file system did not keep.
    pub(crate) warnings: usize,
    /// Verified files whose copy is not there at the end with its size.
    pub(crate) missing: Vec<String>,
    /// Files that were gone or different on the card at a resume (D40).
    pub(crate) source_changed: usize,
    /// Of the errors, files the card did not give, which a resume tries
    /// again (D43).
    pub(crate) to_try_again: usize,
    /// Why it stopped by itself, if it did.
    pub(crate) stopped: Option<Stop>,
}

/// Why an import stopped by itself before its end.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Stop {
    /// Its card was pulled out.
    CardGone,
    /// The disk of the destination ran out of space.
    NoSpace,
    /// The destination took no more copies: why.
    Refused(String),
}

impl Outcome {
    /// It stopped because its card was pulled out.
    pub(crate) fn card_gone(&self) -> bool {
        self.stopped == Some(Stop::CardGone)
    }

    /// Every file has its copy and nothing is wrong.
    pub(crate) fn is_clean(&self) -> bool {
        !self.interrupted
            && self.errors == 0
            && self.pending == 0
            && self.warnings == 0
            && self.missing.is_empty()
            && self.source_changed == 0
    }
}

/// A file of the job.
struct Item {
    record: FileRecord,
    source: PathBuf,
}

impl Item {
    fn source(&self) -> Source<'_> {
        Source {
            path: &self.source,
            size: self.record.size,
            mtime_ns: self.record.mtime_ns,
        }
    }
}

/// The name of the `.part` of a file while it is copied: hidden, short
/// whatever the name of the file, and of this import alone, so that what an
/// interrupted import left can be told from a file of someone else.
fn part_name(import: i64, position: u64) -> String {
    format!(".harvest-{import}-{position}.part")
}

/// The same for the sidecar of a file.
fn sidecar_part_name(import: i64, position: u64) -> String {
    format!(".harvest-{import}-{position}.xmp.part")
}

/// Where the `.part` files of `record` are while it is copied.
fn parts_of(import: i64, destination: &Path, record: &FileRecord) -> [PathBuf; 2] {
    let target = destination.join(&record.target_path);
    [
        target.with_file_name(part_name(import, record.position)),
        target.with_file_name(sidecar_part_name(import, record.position)),
    ]
}

/// What the log says of a failed file.
fn issue_of(error: &CopyError) -> String {
    match error {
        CopyError::Source(e) => format!("{ISSUE_READ}{e}"),
        CopyError::SourceChanged { .. } => ISSUE_CHANGED.to_owned(),
        CopyError::Target(e) => format!("target: {e}"),
        CopyError::NoSpace => ISSUE_NO_SPACE.to_owned(),
        CopyError::Mismatch => ISSUE_MISMATCH.to_owned(),
        CopyError::TargetExists => ISSUE_TARGET_EXISTS.to_owned(),
        CopyError::CannotKeepFiles => ISSUE_CANNOT_KEEP.to_owned(),
    }
}

/// The card of an import, as it was when the import started: what tells
/// later that it was pulled out (D43).
struct Probe {
    root: PathBuf,
    device: Option<u64>,
    /// The device is a block device whose presence the system shows.
    block: bool,
}

impl Probe {
    fn of<F: Fs>(fs: &F, root: &Path) -> Self {
        let device = fs.device_of(root).ok();
        Self {
            root: root.to_owned(),
            device,
            block: device.is_some_and(|d| fs.device_present(d) == Some(true)),
        }
    }
}

/// What a check of the card after a read error found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Card {
    Gone,
    There,
}

/// Whether the card is still there after a read error (D43). The caches
/// of the system answer for a card for a while after it was pulled out,
/// so the device itself is asked: through `known`, a file read before, if
/// there is one.
fn check_card<F: Fs>(fs: &F, probe: &Probe, known: Option<&Path>) -> Card {
    if fs.source_removed() {
        return Card::Gone;
    }
    if let Some(device) = probe.device {
        if fs.device_of(&probe.root).ok() != Some(device) {
            return Card::Gone;
        }
        if probe.block && fs.device_present(device) == Some(false) {
            return Card::Gone;
        }
    }
    let Some(known) = known else {
        return Card::There;
    };
    let read = match fs.read_from_device(known) {
        // No reads past the caches here (FUSE): never by itself a sign of
        // a card gone, a plain read once more says.
        Err(e) if e.raw_os_error() == Some(libc::EINVAL) => copy::read_start(fs, known),
        other => other,
    };
    match read {
        Ok(()) => Card::There,
        Err(_) => Card::Gone,
    }
}

/// What the first stage has for the second.
enum FromCard {
    /// A synced `.part`, with the sum of what was read.
    Part(Part),
    /// The sum alone: a file of this name and size is at the destination,
    /// which the second stage compares it with (D33).
    Sum(String),
}

/// A regular file of `size` bytes is at `path`, itself: a link is no file,
/// so that nothing is written through one. What only tells and counts
/// follows links (`on_disk::in_place`).
fn same_size_file(path: &Path, size: u64) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.is_file() && m.len() == size)
}

/// The first stage of a file: from the card to a synced `.part`, or only
/// to its sum when it may be there already.
fn read_file<F: Fs>(
    fs: &F,
    import: i64,
    destination: &Path,
    item: &Item,
    buffer: &mut [u8],
    on_read: &dyn Fn(u64),
) -> Result<FromCard, CopyError> {
    if same_size_file(
        &destination.join(&item.record.target_path),
        item.record.size,
    ) {
        return copy::sum_source(fs, &item.source(), buffer, on_read).map(FromCard::Sum);
    }
    write_new_part(fs, import, destination, item, buffer, on_read).map(FromCard::Part)
}

/// Reads the file from the card into a new `.part` next to its target.
fn write_new_part<F: Fs>(
    fs: &F,
    import: i64,
    destination: &Path,
    item: &Item,
    buffer: &mut [u8],
    on_read: &dyn Fn(u64),
) -> Result<Part, CopyError> {
    let target = destination.join(&item.record.target_path);
    let folder = target.parent().unwrap_or(destination);
    copy::make_folder(fs, folder)?;
    let part_path = folder.join(part_name(import, item.record.position));
    // Of this import, left by a crash.
    let _ = fs::remove_file(&part_path);
    copy::write_part(fs, &item.source(), &part_path, buffer, on_read)
}

/// What the second stage needs while it goes through the files.
struct Placing<'a, F: Fs> {
    fs: &'a F,
    database: &'a Database,
    probe: Probe,
    /// A file of the card read in this run or an earlier one, for a check
    /// of the card.
    known: Option<PathBuf>,
    /// Why it stopped by itself, once it did.
    stopped: Option<Stop>,
    import: i64,
    destination: &'a Path,
    items: &'a [Item],
    /// The paths of the plan.
    planned: Vec<PathBuf>,
    /// The paths now, with the suffixes given on the way.
    targets: Vec<PathBuf>,
    reserved: Reserved,
    buffer: Vec<u8>,
    meter: &'a Meter<'a>,
    /// The template of the sidecars of this import.
    template: Option<Template>,
}

/// Where a file ended up.
struct Placed {
    target: PathBuf,
    duplicate: bool,
    time_kept: bool,
}

/// What the sum of a file settled.
enum Settled {
    /// The file is at its name, with this sum.
    There(Placed, String),
    /// It is to be copied, and here is its `.part`.
    ToPlace(Part),
}

/// Counts the bytes read from the card and tells the window, at most
/// [`REPORT_EVERY`].
struct Meter<'a> {
    report: Report<'a>,
    read: AtomicU64,
    last: Mutex<Instant>,
}

impl Meter<'_> {
    fn add(&self, bytes: u64) {
        let read = self.read.fetch_add(bytes, Ordering::Relaxed) + bytes;
        let mut last = self.last.lock().unwrap_or_else(|e| e.into_inner());
        if last.elapsed() >= REPORT_EVERY {
            *last = Instant::now();
            drop(last);
            (self.report)(Event::Bytes(read));
        }
    }
}

impl<F: Fs> Placing<'_, F> {
    /// Gives file `index` and the rest of its shot the next free suffix,
    /// noted before a copy takes it.
    fn next_name(&mut self, index: usize) -> Result<(), DbError> {
        let shot = self.items[index].record.shot;
        let end = (index..self.items.len())
            .take_while(|&i| self.items[i].record.shot == shot)
            .count()
            + index;
        let destination = self.destination;
        let names = self.reserved.reserve(&self.planned[index..end], |path| {
            fs::symlink_metadata(destination.join(path)).is_ok()
        });
        for (i, name) in (index..end).zip(names) {
            (self.database).set_target(self.items[i].record.id, &name.to_string_lossy())?;
            self.targets[i] = name;
        }
        Ok(())
    }

    /// The file at `target` has the sum `sum`. With the sum noted for this
    /// file it is the copy this import made before it was cut off, and it
    /// goes on from there; otherwise it was there before (D37).
    fn found(&self, index: usize, target: PathBuf, sum: &str) -> Result<Placed, CopyError> {
        let record = &self.items[index].record;
        let own = record.sha1.as_deref() == Some(sum);
        let time_kept = if own {
            let file =
                source_file::open(&self.destination.join(&target)).map_err(CopyError::Target)?;
            copy::has_time(&file, record.mtime_ns)?
        } else {
            true
        };
        Ok(Placed {
            target,
            duplicate: !own,
            time_kept,
        })
    }

    /// What is left to do with a file whose sum alone was read: nothing
    /// when the file at its name has that sum; otherwise it is read from
    /// the card a second time and copied under the next name (D33).
    fn settle_sum(&mut self, index: usize, sum: String) -> Result<Settled, Failure> {
        let item = &self.items[index];
        let target = self.targets[index].clone();
        let full = self.destination.join(&target);
        if same_size_file(&full, item.record.size) {
            // Both sums come from a read in this import (D37).
            let (existing, _) = copy::sum_on_disk(self.fs, &full, &mut self.buffer)?;
            if existing == sum {
                let placed = self.found(index, target, &sum)?;
                return Ok(Settled::There(placed, sum));
            }
            self.next_name(index)?;
        }
        let meter = self.meter;
        let part = write_new_part(
            self.fs,
            self.import,
            self.destination,
            item,
            &mut self.buffer,
            &|n| meter.add(n),
        )?;
        Ok(Settled::ToPlace(part))
    }

    /// Notes the sum of `part` and gives it its name: from then on a copy
    /// with this sum is known to be of this import.
    fn note_and_place(&mut self, index: usize, part: Part) -> Result<(Placed, String), Failure> {
        self.database
            .mark_copied(self.items[index].record.id, part.sha1())?;
        let sha1 = part.sha1().to_owned();
        Ok((self.place(index, part)?, sha1))
    }

    /// Writes the sidecar of a copy of a photo, without which the file is
    /// not done.
    fn write_sidecar(&self, index: usize, placed: &Placed) -> Result<(), CopyError> {
        let Some(template) = self.template.as_ref() else {
            return Ok(());
        };
        let record = &self.items[index].record;
        if placed.duplicate
            || !matches!(
                scan::kind_of(Path::new(&record.source_path)),
                Some(Kind::Photo | Kind::Raw)
            )
        {
            return Ok(());
        }
        sidecar::write(
            self.fs,
            &self.destination.join(&placed.target),
            template,
            record.session.as_deref().unwrap_or(""),
            &sidecar_part_name(self.import, record.position),
        )
    }

    /// The second stage of a file: compares it with what is at its name,
    /// reads the copy back and gives it the name.
    fn place(&mut self, index: usize, mut part: Part) -> Result<Placed, Failure> {
        let fs = self.fs;
        let item = &self.items[index];
        let meter = self.meter;
        let mut read_back = false;
        loop {
            let target = self.targets[index].clone();
            let full = self.destination.join(&target);
            if let Ok(meta) = fs::symlink_metadata(&full) {
                if meta.is_file() && meta.len() == item.record.size {
                    // Both sums come from a read in this import (D37).
                    let (sum, _) = copy::sum_on_disk(fs, &full, &mut self.buffer)?;
                    if sum == part.sha1() {
                        return Ok(self.found(index, target, &sum)?);
                    }
                }
                self.next_name(index)?;
                continue;
            }
            if !read_back {
                part = copy::verified(fs, &item.source(), part, &mut self.buffer, &|n| {
                    meter.add(n)
                })?;
                read_back = true;
            }
            match part.install(fs, &item.source(), &full) {
                Ok(time_kept) => {
                    return Ok(Placed {
                        target,
                        duplicate: false,
                        time_kept,
                    });
                }
                Err(CopyError::TargetExists) => self.next_name(index)?,
                Err(e) => return Err(e.into()),
            }
        }
    }
}

/// Why the second stage of a file failed: its copy, or the database, which
/// fails the import.
enum Failure {
    Copy(CopyError),
    Database(DbError),
}

impl From<CopyError> for Failure {
    fn from(error: CopyError) -> Self {
        Self::Copy(error)
    }
}

impl From<DbError> for Failure {
    fn from(error: DbError) -> Self {
        Self::Database(error)
    }
}

/// The first stage: the files one by one from the card.
#[expect(clippy::too_many_arguments, reason = "the two stages of one run")]
fn first_stage<F: Fs>(
    fs: &F,
    import: i64,
    destination: &Path,
    items: &[Item],
    chunk: usize,
    stop: &AtomicBool,
    halt: &AtomicBool,
    meter: &Meter<'_>,
    sender: &mpsc::SyncSender<(usize, Result<FromCard, CopyError>)>,
) {
    let mut buffer = vec![0; chunk];
    for (index, item) in items.iter().enumerate() {
        if stop.load(Ordering::Relaxed) || halt.load(Ordering::Relaxed) {
            break;
        }
        let result = read_file(fs, import, destination, item, &mut buffer, &|n| {
            meter.add(n);
        });
        if sender.send((index, result)).is_err() {
            break;
        }
    }
}

/// The second stage: each file read back, named and written down.
fn second_stage<F: Fs>(
    placing: &mut Placing<'_, F>,
    halt: &AtomicBool,
    receiver: &mpsc::Receiver<(usize, Result<FromCard, CopyError>)>,
) -> Result<(), DbError> {
    let database = placing.database;
    let report = placing.meter.report;
    // The files that failed to be read since the last one read, each with
    // whether it had failed before, and how many had not.
    let mut read_errors: Vec<(i64, bool)> = Vec::new();
    let mut first_errors = 0;
    // The files whose copies failed to be written, one after another, for
    // the same reason.
    let mut write_errors: Vec<i64> = Vec::new();
    let mut write_error = None;
    for (index, result) in receiver {
        if halt.load(Ordering::Relaxed) {
            // The `.part` goes with it; the file stays pending.
            continue;
        }
        let record = &placing.items[index].record;
        let settled = match result {
            Ok(FromCard::Part(part)) => placing.note_and_place(index, part),
            Ok(FromCard::Sum(sum)) => match placing.settle_sum(index, sum) {
                Ok(Settled::There(placed, sha1)) => Ok((placed, sha1)),
                Ok(Settled::ToPlace(part)) => placing.note_and_place(index, part),
                Err(e) => Err(e),
            },
            Err(e) => Err(Failure::Copy(e)),
        };
        let settled = match settled {
            Ok(settled) => Ok(settled),
            Err(Failure::Copy(e)) => Err(e),
            Err(Failure::Database(e)) => return Err(e),
        };
        let failed = |error: &CopyError| -> Result<(), DbError> {
            let issue = issue_of(error);
            database.mark_error(record.id, &issue)?;
            report(Event::Error);
            Ok(())
        };
        if settled.is_ok() {
            read_errors.clear();
            first_errors = 0;
            placing.known = Some(placing.items[index].source.clone());
        }
        // A copy the destination refused, by the number of its error when
        // the system gave one: a run of the same refusal stops the import.
        let refused = match &settled {
            Err(CopyError::Target(e)) => Some(e.raw_os_error()),
            _ => None,
        };
        // Only a refusal adds to the run, so it is empty while none came.
        if refused != write_error {
            write_errors.clear();
        }
        write_error = refused;
        match settled {
            Ok((placed, sha1)) => {
                let target = placed.target.to_string_lossy().into_owned();
                if let Err(error) = placing.write_sidecar(index, &placed) {
                    // The copy stays and the file is not done: a resume
                    // writes what is missing.
                    let issue = sidecar::issue(&error, &placing.destination.join(&placed.target));
                    database.note_issue(record.id, &issue)?;
                    report(Event::Error);
                    if matches!(error, CopyError::NoSpace) {
                        placing.stopped = Some(Stop::NoSpace);
                        halt.store(true, Ordering::Relaxed);
                    }
                    continue;
                }
                let copy = placing.destination.join(&placed.target);
                database.mark_verified(
                    record.id,
                    &Verified {
                        target_path: &target,
                        copy: &copy,
                        mtime_ns: fs::metadata(&copy)
                            .ok()
                            .as_ref()
                            .and_then(on_disk::mtime_ns),
                        sha1: &sha1,
                        duplicate: placed.duplicate,
                        warning: (!placed.time_kept).then_some(ISSUE_TIME),
                    },
                )?;
                report(Event::Done {
                    position: record.position,
                    copy,
                });
            }
            Err(error @ (CopyError::Source(_) | CopyError::SourceChanged { .. })) => {
                let source = placing.items[index].source.display();
                let others = placing
                    .known
                    .as_deref()
                    .filter(|k| **k != *placing.items[index].source);
                let known = matches!(error, CopyError::Source(_)) && unread_before(record);
                if !known {
                    first_errors += 1;
                }
                match check_card(placing.fs, &placing.probe, others) {
                    Card::Gone => {
                        glib::g_message!("harvest", "{source}: {error}; the card is gone");
                        // They failed as it went: a resume copies them, and
                        // still knows which failed before.
                        for (file, known) in read_errors.drain(..) {
                            if known {
                                database.retry(file)?;
                            } else {
                                database.reopen(file)?;
                            }
                        }
                        placing.stopped = Some(Stop::CardGone);
                        halt.store(true, Ordering::Relaxed);
                    }
                    Card::There if first_errors >= READ_ERRORS_IN_A_ROW => {
                        glib::g_message!(
                            "harvest",
                            "{source}: {error}; {READ_ERRORS_IN_A_ROW} files in a row could not be read, the import stops"
                        );
                        halt.store(true, Ordering::Relaxed);
                    }
                    Card::There => {
                        glib::g_message!("harvest", "{source}: {error}; the card is there");
                        read_errors.push((record.id, known));
                        // Tried once more, and failed again.
                        let again = earlier_failure(record).is_some();
                        match &error {
                            CopyError::Source(_) if again => {
                                let issue = unreadable(&issue_of(&error));
                                database.mark_error(record.id, &issue)?;
                                report(Event::Error);
                            }
                            _ => failed(&error)?,
                        }
                    }
                }
            }
            // The file waits with the rest: "Finish the Import" copies it
            // once there is space.
            Err(CopyError::NoSpace) => {
                placing.stopped = Some(Stop::NoSpace);
                halt.store(true, Ordering::Relaxed);
            }
            Err(CopyError::Target(e))
                if e.raw_os_error() == Some(libc::EROFS)
                    || write_errors.len() + 1 >= WRITE_ERRORS_IN_A_ROW =>
            {
                let target = placing.destination.join(&record.target_path);
                glib::g_message!(
                    "harvest",
                    "{}: cannot write the copy: {e}; the destination refuses the copies, the import stops",
                    target.display()
                );
                // They failed as it went: finishing copies them.
                for file in write_errors.drain(..) {
                    database.reopen(file)?;
                }
                placing.stopped = Some(Stop::Refused(e.to_string()));
                halt.store(true, Ordering::Relaxed);
            }
            Err(error @ CopyError::Target(_)) => {
                write_errors.push(record.id);
                failed(&error)?;
            }
            Err(error) => failed(&error)?,
        }
    }
    Ok(())
}

/// Copies the files of import `import` still `pending`, telling `report`
/// how it goes. Setting `stop` lets the files under way finish and leaves
/// the rest `pending`.
#[expect(clippy::too_many_arguments, reason = "what one run of an import needs")]
pub(crate) fn run<F: Fs>(
    fs: &F,
    database: &Database,
    import: i64,
    source_root: &Path,
    destination: &Path,
    chunk: usize,
    stop: &AtomicBool,
    report: Report<'_>,
) -> Result<Outcome, DbError> {
    let started = Instant::now();
    let records = database.files(import)?;
    let whole_import = records.iter().all(|r| r.state == FileState::Pending);
    let mut reserved = Reserved::default();
    for record in &records {
        reserved.add(Path::new(&record.target_path));
    }
    report(Event::Started {
        files: records.clone(),
    });
    // A file read in an earlier run, for a check of the card.
    let known_file = records
        .iter()
        .find(|r| r.state.has_copy())
        .map(|r| source_root.join(&r.source_path));
    let mut items = Vec::new();
    for record in records {
        if record.state != FileState::Pending {
            continue;
        }
        if record.size == 0 {
            database.mark_error(record.id, ISSUE_EMPTY)?;
            report(Event::Error);
            continue;
        }
        items.push(Item {
            source: source_root.join(&record.source_path),
            record,
        });
    }

    let halt = AtomicBool::new(false);
    let meter = Meter {
        report,
        read: AtomicU64::new(0),
        last: Mutex::new(Instant::now()),
    };
    let (sender, receiver) = mpsc::sync_channel(QUEUE - 1);
    let targets: Vec<PathBuf> = items
        .iter()
        .map(|i| PathBuf::from(&i.record.target_path))
        .collect();
    let mut placing = Placing {
        fs,
        database,
        probe: Probe::of(fs, source_root),
        known: known_file,
        stopped: None,
        import,
        destination,
        items: &items,
        planned: targets.clone(),
        targets,
        reserved,
        buffer: vec![0; chunk],
        meter: &meter,
        template: database
            .import_template(import)?
            .map(|text| Template::from_stored(&text))
            .filter(|template| !template.is_empty()),
    };

    thread::scope(|scope| -> Result<(), DbError> {
        let (items, halt, meter) = (&items, &halt, &meter);
        scope.spawn(move || {
            first_stage(
                fs,
                import,
                destination,
                items,
                chunk,
                stop,
                halt,
                meter,
                &sender,
            );
        });
        let result = second_stage(&mut placing, halt, &receiver);
        // Whatever happened, the first stage stops and its files go.
        halt.store(true, Ordering::Relaxed);
        drop(receiver);
        result
    })?;
    report(Event::Bytes(meter.read.load(Ordering::Relaxed)));

    let outcome = outcome_of(database, import, destination)?;
    // Files to try again keep it open until they are copied or it is
    // ended (D43).
    let state = if outcome.pending > 0 || outcome.to_try_again > 0 {
        ImportState::Interrupted
    } else {
        ImportState::Finished
    };
    database.set_import_state(import, state, unix_now())?;
    // Only a run from start to end says how fast a card is.
    if whole_import && state == ImportState::Finished {
        let bytes = items.iter().map(|i| i.record.size).sum();
        let ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        database.set_speed(import, bytes, ms.max(1))?;
    }
    Ok(Outcome {
        interrupted: state == ImportState::Interrupted,
        stopped: placing.stopped,
        ..outcome
    })
}

/// Starts `request` on a thread of its own: the checks, the plan and the
/// copying. The window follows it through the events.
pub(crate) fn start<F: Fs + Send + 'static>(
    fs: F,
    request: Request,
    database: PathBuf,
    stop: Arc<AtomicBool>,
) -> async_channel::Receiver<Event> {
    on_thread(move |report| {
        let checked = match check(&fs, &request) {
            Ok(checked) => checked,
            Err(refused) => return Event::Refused(refused),
        };
        ended(Database::open(&database).and_then(|mut database| {
            let id = plan(&mut database, &request, &checked, unix_now())?;
            let outcome = run(
                &fs,
                &database,
                id,
                &request.source.path,
                &request.destination,
                copy::CHUNK,
                &stop,
                report,
            )?;
            Ok((id, outcome))
        }))
    })
}

/// Runs `work` on the thread of an import; what it reports and, at the
/// end, what it returns come through the receiver.
fn on_thread(
    work: impl FnOnce(Report<'_>) -> Event + Send + 'static,
) -> async_channel::Receiver<Event> {
    let (sender, receiver) = async_channel::unbounded();
    let spawned = thread::Builder::new().name("import".into()).spawn({
        let sender = sender.clone();
        move || {
            let report = |event| {
                let _ = sender.send_blocking(event);
            };
            report(work(&report));
        }
    });
    if let Err(e) = spawned {
        let _ = sender.try_send(Event::Failed(DbError::Io(e)));
    }
    receiver
}

/// The event an import ends with.
fn ended(result: Result<(i64, Outcome), DbError>) -> Event {
    match result {
        Ok((import, outcome)) => Event::Finished { import, outcome },
        Err(e) => Event::Failed(e),
    }
}

/// The time now, as the database keeps it.
pub(crate) fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|since| i64::try_from(since.as_secs()).ok())
        .unwrap_or(0)
}

/// Counts the states of the files and checks that each verified one has
/// its copy, of its size (PLAN.md 4.5).
pub(crate) fn outcome_of(
    database: &Database,
    import: i64,
    destination: &Path,
) -> Result<Outcome, DbError> {
    let files = database.files(import)?;
    let mut outcome = counted(&files);
    outcome.missing = (files.into_iter())
        .filter(|file| file.state.has_copy())
        .filter(|file| !on_disk::in_place(&destination.join(&file.target_path), file.size))
        .map(|file| file.target_path)
        .collect();
    Ok(outcome)
}

/// The states of these files counted, with no copy looked at.
pub(crate) fn counted(files: &[FileRecord]) -> Outcome {
    let mut outcome = Outcome::default();
    for file in files {
        outcome.source_changed += usize::from(file.source_changed);
        match file.state {
            FileState::Pending | FileState::Copied => outcome.pending += 1,
            FileState::Error => {
                outcome.errors += 1;
                outcome.to_try_again += usize::from(to_try_again(file));
            }
            FileState::Verified | FileState::Uploaded | FileState::DeletedFromCard => {
                outcome.verified += 1;
                outcome.duplicates += usize::from(file.duplicate);
                outcome.warnings += usize::from(file.error.is_some());
            }
        }
    }
    outcome
}

/// The time of a file on the card is what the plan says, or that time
/// moved by a time zone (D40).
pub(crate) fn same_time(planned: i64, now: i64) -> bool {
    let apart = planned.abs_diff(now);
    apart == 0 || (apart <= LARGEST_ZONE_NS && apart.is_multiple_of(QUARTER_NS))
}

/// The file at `path` has the size and time of the plan.
fn same_on_card(path: &Path, record: &FileRecord) -> bool {
    fs::metadata(path).is_ok_and(|m| {
        let now = m.mtime().saturating_mul(1_000_000_000) + m.mtime_nsec();
        m.is_file() && m.len() == record.size && same_time(record.mtime_ns, now)
    })
}

/// An unfinished import compared with what is on the card now (D40).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Comparison {
    pub(crate) import: i64,
    pub(crate) label: String,
    pub(crate) destination: PathBuf,
    /// The files of the plan.
    pub(crate) total: usize,
    /// The files left to copy that are still as planned.
    pub(crate) left: usize,
    /// The files of the plan gone or different on the card.
    pub(crate) changed: Vec<i64>,
    /// The files that could not be copied are tried again (D51).
    pub(crate) try_again: bool,
}

/// Why an import was not compared with its source.
#[derive(Debug)]
pub(crate) enum CompareError {
    /// The card, or the folder, is not there: a file missing for that is
    /// no changed file, and nothing is noted (D72).
    Absent,
    Database(DbError),
}

impl From<DbError> for CompareError {
    fn from(error: DbError) -> Self {
        Self::Database(error)
    }
}

/// Compares each file of the plan with the card: its path, size and time.
/// A file whose `.part` was written is read again and compared with the
/// sum noted then.
pub(crate) fn compare_with_source<F: Fs>(
    fs: &F,
    database: &Database,
    unfinished: &Unfinished,
    root: &Path,
) -> Result<Comparison, CompareError> {
    compare(fs, database, unfinished, root, false)
}

/// As [`compare_with_source`], to try again every file of a finished import
/// that could not be copied (D51).
pub(crate) fn compare_to_try_again<F: Fs>(
    fs: &F,
    database: &Database,
    import: &Unfinished,
    root: &Path,
) -> Result<Comparison, CompareError> {
    compare(fs, database, import, root, true)
}

/// A file missing or different is changed only while the card is there,
/// asked as after a read error of an import (D43); the card or the folder
/// gone is [`CompareError::Absent`].
fn compare<F: Fs>(
    fs: &F,
    database: &Database,
    unfinished: &Unfinished,
    root: &Path,
    try_again: bool,
) -> Result<Comparison, CompareError> {
    let probe = Probe::of(fs, root);
    if probe.device.is_none() {
        return Err(CompareError::Absent);
    }
    let records = database.files(unfinished.id)?;
    let mut buffer = vec![0; copy::CHUNK];
    let mut changed = Vec::new();
    // A file found as planned, to ask the card through.
    let mut known = None;
    let mut left = 0;
    for record in &records {
        let again = to_try_again(record) || (try_again && failed(record));
        if record.state == FileState::Error && !again {
            continue;
        }
        let path = root.join(&record.source_path);
        let copied = record.state == FileState::Copied;
        if !as_planned(fs, &path, record, copied, &mut buffer) {
            changed.push(record.id);
            continue;
        }
        if known.is_none() {
            known = Some(path);
        }
        if again || matches!(record.state, FileState::Pending | FileState::Copied) {
            left += 1;
        }
    }
    if !changed.is_empty() {
        gone_meanwhile(fs, &probe, known.as_deref())?;
    }
    Ok(Comparison {
        import: unfinished.id,
        label: unfinished.label.clone(),
        destination: PathBuf::from(&unfinished.destination),
        total: records.len(),
        left,
        changed,
        try_again,
    })
}

/// The files of `import` noted as changed on the card (D40) that are on it
/// as planned after all, by size, time and, where the plan has it, the sum
/// read before, are no more changed (D73): one left out for that goes back
/// to be copied, and the import is unfinished again. A card gone meanwhile
/// changes nothing (D72). How many came back.
pub(crate) fn recheck_changed<F: Fs>(
    fs: &F,
    database: &Database,
    import: i64,
    root: &Path,
) -> Result<usize, CompareError> {
    let probe = Probe::of(fs, root);
    if probe.device.is_none() {
        return Err(CompareError::Absent);
    }
    let mut buffer = vec![0; copy::CHUNK];
    let mut same = Vec::new();
    let mut differ = false;
    let mut known = None;
    for record in database
        .files(import)?
        .into_iter()
        .filter(|r| r.source_changed)
    {
        let path = root.join(&record.source_path);
        let summed = record.sha1.is_some();
        if as_planned(fs, &path, &record, summed, &mut buffer) {
            known.get_or_insert(path);
            same.push(record);
        } else {
            differ = true;
        }
    }
    if differ {
        gone_meanwhile(fs, &probe, known.as_deref())?;
    }
    let mut reopened = false;
    for record in &same {
        reopened |=
            record.state == FileState::Error && record.error.as_deref() == Some(ISSUE_CHANGED);
        database.restore_changed(record.id)?;
    }
    if reopened {
        database.set_import_state(import, ImportState::Interrupted, unix_now())?;
    }
    Ok(same.len())
}

/// The file of `record` is at `path` on the card as planned: by its size
/// and time, and by the sum read before when `summed`.
fn as_planned<F: Fs>(
    fs: &F,
    path: &Path,
    record: &FileRecord,
    summed: bool,
    buffer: &mut [u8],
) -> bool {
    if !same_on_card(path, record) {
        return false;
    }
    if !summed {
        return true;
    }
    let source = Source {
        path,
        size: record.size,
        mtime_ns: record.mtime_ns,
    };
    let sum = copy::sum_source(fs, &source, buffer, &|_| {});
    sum.ok().as_deref() == record.sha1.as_deref()
}

/// What looked changed on the card is no change when the card went
/// meanwhile, asked through `known`, a file found as planned (D72, D43).
fn gone_meanwhile<F: Fs>(fs: &F, probe: &Probe, known: Option<&Path>) -> Result<(), CompareError> {
    if check_card(fs, probe, known) == Card::Gone {
        return Err(CompareError::Absent);
    }
    Ok(())
}

/// Notes what changed on the card: a file not copied yet is an error, and
/// a copy already there stays, marked, as it may be the only one of the
/// old content. Either way the deletion gate stays closed (D40). What a
/// break left of its `.part` files goes.
fn apply_comparison(database: &Database, comparison: &Comparison) -> Result<(), DbError> {
    database.reopen_copied(comparison.import)?;
    database.mark_resumed(comparison.import)?;
    let records = database.files(comparison.import)?;
    for record in &records {
        let again = to_try_again(record) || (comparison.try_again && failed(record));
        if comparison.changed.contains(&record.id) {
            database.mark_source_changed(record.id)?;
            if record.state == FileState::Pending {
                database.mark_error(record.id, ISSUE_CHANGED)?;
            } else if again {
                database.settle(record.id, ISSUE_CHANGED)?;
            }
        } else if again {
            // Its error stays with it: failing once more makes it final.
            database.retry(record.id)?;
        }
        if matches!(record.state, FileState::Pending | FileState::Error) {
            for part in parts_of(comparison.import, &comparison.destination, record) {
                let _ = fs::remove_file(part);
            }
        }
    }
    Ok(())
}

/// What to do with an unfinished import.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Resume {
    /// Copy the files left that are still as planned.
    Finish,
    /// Leave them: the import ends here, with what it has.
    End,
}

/// Goes on with an unfinished import on a thread of its own.
pub(crate) fn resume<F: Fs + Send + 'static>(
    fs: F,
    comparison: Comparison,
    root: PathBuf,
    how: Resume,
    database: PathBuf,
    stop: Arc<AtomicBool>,
) -> async_channel::Receiver<Event> {
    on_thread(move |report| {
        // Nothing is noted then: the import waits as it was.
        if how == Resume::Finish
            && let Err(refused) = lasting_folder(&comparison.destination)
        {
            return Event::Refused(refused);
        }
        ended(Database::open(&database).and_then(|database| {
            apply_comparison(&database, &comparison)?;
            let import = comparison.import;
            let destination = &comparison.destination;
            let outcome = match how {
                Resume::Finish => run(
                    &fs,
                    &database,
                    import,
                    &root,
                    destination,
                    copy::CHUNK,
                    &stop,
                    report,
                )?,
                Resume::End => end_import(&database, import, destination)?,
            };
            Ok((import, outcome))
        }))
    })
}

/// Ends an import with its files left marked as not copied. The numbers
/// of the counter it took are not given again.
fn end_import(database: &Database, import: i64, destination: &Path) -> Result<Outcome, DbError> {
    for record in database.files(import)? {
        let issue = record.error.as_deref().unwrap_or("");
        if record.state == FileState::Pending {
            // A copy without its sidecar is not a file left uncopied, and a
            // file the card did not give stays one.
            let issue = match earlier_failure(&record) {
                Some(issue) if issue.starts_with(ISSUE_READ) => unreadable(issue),
                Some(issue) => issue.to_owned(),
                None if issue.is_empty() => ISSUE_ABANDONED.to_owned(),
                None => issue.to_owned(),
            };
            database.mark_error(record.id, &issue)?;
        } else if to_try_again(&record) {
            database.settle(record.id, &unreadable(issue))?;
        }
    }
    database.set_import_state(import, ImportState::Finished, unix_now())?;
    outcome_of(database, import, destination)
}

/// Why an import cannot be abandoned.
#[derive(Debug)]
pub(crate) enum CannotAbandon {
    /// Its destination is not there, or does not let a `.part` go.
    Destination(io::Error),
    Database(DbError),
}

impl From<DbError> for CannotAbandon {
    fn from(e: DbError) -> Self {
        Self::Database(e)
    }
}

/// Ends an unfinished import without its card (D111): the files left are
/// abandoned, as by [`Resume::End`], and the `.part` files a break left of
/// them go, by the names the database gives them and only as plain files.
/// They go first: when one cannot, or the destination is not there, the
/// import stays unfinished.
pub(crate) fn abandon(database: &Database, unfinished: &Unfinished) -> Result<(), CannotAbandon> {
    let destination = Path::new(&unfinished.destination);
    fs::read_dir(destination).map_err(CannotAbandon::Destination)?;
    for record in database.files(unfinished.id)? {
        if !matches!(
            record.state,
            FileState::Pending | FileState::Copied | FileState::Error
        ) {
            continue;
        }
        for part in parts_of(unfinished.id, destination, &record) {
            if fs::symlink_metadata(&part).is_ok_and(|found| found.is_file()) {
                fs::remove_file(&part).map_err(CannotAbandon::Destination)?;
            }
        }
    }
    database.reopen_copied(unfinished.id)?;
    database.mark_resumed(unfinished.id)?;
    end_import(database, unfinished.id, destination)?;
    Ok(())
}

#[cfg(test)]
mod card_test;
#[cfg(test)]
mod tests;
