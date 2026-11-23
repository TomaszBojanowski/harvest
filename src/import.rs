// SPDX-License-Identifier: GPL-3.0-or-later

//! An import as a whole (PLAN.md 4.5, D33–D40): the checks before the
//! first read, the plan in the database, the copying and the check of
//! completeness at the end. It knows nothing of windows.
//!
//! The copying has two stages on two threads, so that the check of file k
//! runs while file k + 1 comes from the card: the card is read one file at
//! a time, and at most [`QUEUE`] files wait between the stages. The second
//! stage alone writes to the database.

#![cfg_attr(not(test), expect(dead_code, reason = "the window starts the job"))]

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::Instant;

use crate::copy::{self, CopyError, Fs, Part, Source};
use crate::db::{Database, DbError, FileRecord, FileState, ImportState, NewFile, NewImport};
use crate::pattern::{Fields, Pattern, PatternError, Reserved};
use crate::scan::{Kind, MediaFile};

/// The least room left on the disk after an import (D36).
const MIN_MARGIN: u64 = 100_000_000;

/// The largest file FAT can hold.
const FAT_MAX_FILE: u64 = 0xFFFF_FFFF;

/// The files waiting between the two stages.
const QUEUE: usize = 2;

/// What the log says of a file with a problem.
const ISSUE_EMPTY: &str = "empty";
const ISSUE_TIME: &str = "time_not_kept";

/// The bytes that must be free for an import of `size` bytes (D36): all of
/// it and 1% of it, at least 100 MB.
pub fn space_needed(size: u64) -> u64 {
    size.saturating_add((size / 100).max(MIN_MARGIN))
}

/// Where an import comes from.
#[derive(Clone, Debug)]
pub struct SourceFacts {
    /// `card` or `folder`.
    pub kind: &'static str,
    pub label: String,
    pub uuid: Option<String>,
    /// The folder the paths of the files are relative to in the database.
    pub path: PathBuf,
}

/// A shot to import: one file, or a JPEG and its RAW file.
#[derive(Clone, Debug)]
pub struct ShotRequest {
    pub files: Vec<MediaFile>,
    /// The name of its session; may be empty.
    pub session: String,
}

/// What the import panel asks for.
#[derive(Clone, Debug)]
pub struct Request {
    pub source: SourceFacts,
    pub destination: PathBuf,
    pub pattern: String,
    pub shots: Vec<ShotRequest>,
    /// The digits of `{counter}`.
    pub digits: usize,
    /// The values of `{type}`.
    pub photos: String,
    pub videos: String,
}

/// Why an import does not start.
#[derive(Debug)]
pub enum Refused {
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
    Destination(io::Error),
}

/// What the checks before the start found, for an import that can go.
#[derive(Debug)]
pub struct Checked {
    pub pattern: Pattern,
    /// Files of 0 bytes, usually a sign of a damaged card: a warning before
    /// the start, and they are not copied.
    pub empty_files: Vec<String>,
}

/// The folder nearest to `path` that exists: `path` itself, or what it
/// will be made in.
fn existing_folder(path: &Path) -> Option<&Path> {
    path.ancestors().find(|p| p.is_dir())
}

fn all_files(request: &Request) -> impl Iterator<Item = &MediaFile> {
    request.shots.iter().flat_map(|s| &s.files)
}

/// The checks before the first read of the card (PLAN.md 4.3, 4.5, D36,
/// D39).
pub fn check<F: Fs>(fs: &F, request: &Request) -> Result<Checked, Refused> {
    let pattern = Pattern::parse(&request.pattern).map_err(Refused::Pattern)?;
    if pattern.uses_session() {
        let unnamed = request
            .shots
            .iter()
            .filter(|s| s.session.trim().is_empty())
            .count();
        if unnamed > 0 {
            return Err(Refused::SessionsWithoutName(unnamed));
        }
    }
    let folder = existing_folder(&request.destination)
        .ok_or_else(|| Refused::Destination(io::Error::from_raw_os_error(libc::ENOENT)))?;
    if fs.is_fat(folder).map_err(Refused::Destination)? {
        let too_large: Vec<String> = all_files(request)
            .filter(|f| f.size > FAT_MAX_FILE)
            .map(|f| f.name.clone())
            .collect();
        if !too_large.is_empty() {
            return Err(Refused::TooLargeForFat(too_large));
        }
    }
    let size: u64 = all_files(request).map(|f| f.size).sum();
    let needed = space_needed(size);
    let free = fs.free_space(folder).map_err(Refused::Destination)?;
    if free < needed {
        return Err(Refused::NoSpace { needed, free });
    }
    // The check makes files of its own there: not for an import that is
    // going to find everything in place and write nothing.
    if !all_in_place(&pattern, request) {
        copy::check_keeps_files(fs, folder).map_err(|e| match e {
            CopyError::CannotKeepFiles => Refused::CannotKeepFiles,
            CopyError::Target(e) => Refused::Destination(e),
            other => Refused::Destination(io::Error::other(other.to_string())),
        })?;
    }
    let empty_files = all_files(request)
        .filter(|f| f.size == 0)
        .map(|f| f.name.clone())
        .collect();
    Ok(Checked {
        pattern,
        empty_files,
    })
}

/// A file of the same size is already at the path of every file. A pattern
/// with a counter gives new paths, so it never is.
fn all_in_place(pattern: &Pattern, request: &Request) -> bool {
    !pattern.uses_counter()
        && request.shots.iter().all(|shot| {
            shot.files.iter().all(|file| {
                let path = planned_path(pattern, request, file, &shot.session, 0);
                same_size_file(&request.destination.join(path), file.size)
            })
        })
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
pub fn target_path(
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
    })
}

/// A different file is at `path`: it has another size. One of the same size
/// may be this very file, which the sums tell when it is copied (D37).
fn holds_other_file(path: &Path, size: u64) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| !m.is_file() || m.len() != size)
}

/// Writes down the import, with the path of each file and the numbers of
/// the counter it takes, in one transaction (D35). Both files of a pair
/// share a number and a suffix.
pub fn plan(
    database: &mut Database,
    request: &Request,
    checked: &Checked,
    now: i64,
) -> Result<i64, DbError> {
    let numbers = if checked.pattern.uses_counter() {
        request.shots.len() as u64
    } else {
        0
    };
    let import = NewImport {
        started_at: now,
        source_kind: request.source.kind,
        source_label: request.source.label.clone(),
        source_uuid: request.source.uuid.clone(),
        source_path: request.source.path.to_string_lossy().into_owned(),
        destination: request.destination.to_string_lossy().into_owned(),
        pattern: request.pattern.clone(),
    };
    database.plan_import(&import, numbers, |first| {
        let mut reserved = Reserved::default();
        let mut files = Vec::new();
        for (shot, request_shot) in request.shots.iter().enumerate() {
            let counter = first + shot as u64;
            let paths: Vec<PathBuf> = request_shot
                .files
                .iter()
                .map(|file| {
                    planned_path(
                        &checked.pattern,
                        request,
                        file,
                        &request_shot.session,
                        counter,
                    )
                })
                .collect();
            let sizes: Vec<(PathBuf, u64)> = paths
                .iter()
                .cloned()
                .zip(request_shot.files.iter().map(|f| f.size))
                .collect();
            // A suffix keeps its position in the name, so a candidate is
            // told by its folder and extension.
            let targets = reserved.reserve(&paths, |candidate| {
                let size = sizes
                    .iter()
                    .find(|(path, _)| {
                        path.parent() == candidate.parent()
                            && path.extension() == candidate.extension()
                    })
                    .map_or(0, |(_, size)| *size);
                holds_other_file(&request.destination.join(candidate), size)
            });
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
                    taken: file.taken.as_ref().map(|t| t.time.iso()),
                    camera: file.camera.clone(),
                    target_path: target.to_string_lossy().into_owned(),
                });
            }
        }
        files
    })
}

/// What an import did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Outcome {
    /// Interrupted with files left, which a resume finishes.
    pub interrupted: bool,
    /// Files with a verified copy, duplicates among them.
    pub verified: usize,
    /// Of those, files that were at the destination already.
    pub duplicates: usize,
    pub errors: usize,
    /// Left to copy.
    pub pending: usize,
    /// Copies that are good but with something not right, such as a time
    /// the file system did not keep.
    pub warnings: usize,
    /// Verified files whose copy is not there at the end with its size.
    pub missing: Vec<String>,
}

impl Outcome {
    /// Every file has its copy and nothing is wrong: the condition of the
    /// deletion gate (PLAN.md 4.8) on the side of copying.
    pub fn is_clean(&self) -> bool {
        !self.interrupted
            && self.errors == 0
            && self.pending == 0
            && self.warnings == 0
            && self.missing.is_empty()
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

/// What the log says of a failed file.
fn issue_of(error: &CopyError) -> String {
    match error {
        CopyError::Source(e) => format!("source: {e}"),
        CopyError::SourceChanged { .. } => "source_changed".to_owned(),
        CopyError::Target(e) => format!("target: {e}"),
        CopyError::NoSpace => "no_space".to_owned(),
        CopyError::Mismatch => "mismatch".to_owned(),
        CopyError::TargetExists => "target_exists".to_owned(),
        CopyError::CannotKeepFiles => "cannot_keep_files".to_owned(),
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

/// A regular file of `size` bytes is at `path`.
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
) -> Result<FromCard, CopyError> {
    if same_size_file(
        &destination.join(&item.record.target_path),
        item.record.size,
    ) {
        return copy::sum_source(fs, &item.source(), buffer).map(FromCard::Sum);
    }
    write_new_part(fs, import, destination, item, buffer).map(FromCard::Part)
}

/// Reads the file from the card into a new `.part` next to its target.
fn write_new_part<F: Fs>(
    fs: &F,
    import: i64,
    destination: &Path,
    item: &Item,
    buffer: &mut [u8],
) -> Result<Part, CopyError> {
    let target = destination.join(&item.record.target_path);
    let folder = target.parent().unwrap_or(destination);
    copy::make_folder(fs, folder)?;
    let part_path = folder.join(part_name(import, item.record.position));
    // Of this import, left by a crash.
    let _ = fs::remove_file(&part_path);
    copy::write_part(fs, &item.source(), &part_path, buffer)
}

/// What the second stage needs while it goes through the files.
struct Placing<'a, F: Fs> {
    fs: &'a F,
    import: i64,
    destination: &'a Path,
    items: &'a [Item],
    /// The paths of the plan.
    planned: Vec<PathBuf>,
    /// The paths now, with the suffixes given on the way.
    targets: Vec<PathBuf>,
    reserved: Reserved,
    buffer: Vec<u8>,
}

/// Where a file ended up.
struct Placed {
    target: PathBuf,
    duplicate: bool,
    time_kept: bool,
}

impl<F: Fs> Placing<'_, F> {
    /// Gives file `index` and the rest of its shot the next free suffix.
    fn next_name(&mut self, index: usize) {
        let shot = self.items[index].record.shot;
        let end = (index..self.items.len())
            .take_while(|&i| self.items[i].record.shot == shot)
            .count()
            + index;
        let destination = self.destination;
        let names = self.reserved.reserve(&self.planned[index..end], |path| {
            fs::symlink_metadata(destination.join(path)).is_ok()
        });
        for (slot, name) in self.targets[index..end].iter_mut().zip(names) {
            *slot = name;
        }
    }

    /// What is left to do with a file whose sum alone was read: nothing
    /// when the file at its name has that sum; otherwise it is read from
    /// the card a second time and copied under the next name (D33).
    fn settle_sum(&mut self, index: usize, sum: String) -> Result<(Placed, String), CopyError> {
        let item = &self.items[index];
        let target = self.targets[index].clone();
        let full = self.destination.join(&target);
        if same_size_file(&full, item.record.size) {
            // Both sums come from a read in this import (D37).
            let (existing, _) = copy::sum_on_disk(self.fs, &full, &mut self.buffer)?;
            if existing == sum {
                let placed = Placed {
                    target,
                    duplicate: true,
                    time_kept: true,
                };
                return Ok((placed, sum));
            }
            self.next_name(index);
        }
        let part = write_new_part(
            self.fs,
            self.import,
            self.destination,
            item,
            &mut self.buffer,
        )?;
        let sha1 = part.sha1().to_owned();
        self.place(index, part).map(|placed| (placed, sha1))
    }

    /// The second stage of a file: compares it with what is at its name,
    /// reads the copy back and gives it the name.
    fn place(&mut self, index: usize, mut part: Part) -> Result<Placed, CopyError> {
        let fs = self.fs;
        let item = &self.items[index];
        let mut read_back = false;
        loop {
            let target = self.targets[index].clone();
            let full = self.destination.join(&target);
            if let Ok(meta) = fs::symlink_metadata(&full) {
                if meta.is_file() && meta.len() == item.record.size {
                    // Both sums come from a read in this import (D37).
                    let (sum, _) = copy::sum_on_disk(fs, &full, &mut self.buffer)?;
                    if sum == part.sha1() {
                        return Ok(Placed {
                            target,
                            duplicate: true,
                            time_kept: true,
                        });
                    }
                }
                self.next_name(index);
                continue;
            }
            if !read_back {
                part = copy::verified(fs, &item.source(), part, &mut self.buffer)?;
                read_back = true;
            }
            match part.install(fs, item.record.mtime_ns, &full) {
                Ok(time_kept) => {
                    return Ok(Placed {
                        target,
                        duplicate: false,
                        time_kept,
                    });
                }
                Err(CopyError::TargetExists) => self.next_name(index),
                Err(e) => return Err(e),
            }
        }
    }
}

/// Copies the files of import `import` still `pending`. Setting `stop`
/// lets the files under way finish and leaves the rest `pending`.
pub fn run<F: Fs>(
    fs: &F,
    database: &Database,
    import: i64,
    source_root: &Path,
    destination: &Path,
    chunk: usize,
    stop: &AtomicBool,
) -> Result<Outcome, DbError> {
    let started = Instant::now();
    let records = database.files(import)?;
    let whole_import = records.iter().all(|r| r.state == FileState::Pending);
    let mut reserved = Reserved::default();
    for record in &records {
        reserved.add(Path::new(&record.target_path));
    }
    let mut items = Vec::new();
    for record in records {
        if record.state != FileState::Pending {
            continue;
        }
        if record.size == 0 {
            database.mark_error(record.id, ISSUE_EMPTY)?;
            continue;
        }
        items.push(Item {
            source: source_root.join(&record.source_path),
            record,
        });
    }

    let halt = AtomicBool::new(false);
    let (sender, receiver) = mpsc::sync_channel::<(usize, Result<FromCard, CopyError>)>(QUEUE - 1);
    let targets: Vec<PathBuf> = items
        .iter()
        .map(|i| PathBuf::from(&i.record.target_path))
        .collect();
    let mut placing = Placing {
        fs,
        import,
        destination,
        items: &items,
        planned: targets.clone(),
        targets,
        reserved,
        buffer: vec![0; chunk],
    };

    let written = thread::scope(|scope| -> Result<(), DbError> {
        let items = &items;
        let halt = &halt;
        scope.spawn(move || {
            let mut buffer = vec![0; chunk];
            for (index, item) in items.iter().enumerate() {
                if stop.load(Ordering::Relaxed) || halt.load(Ordering::Relaxed) {
                    break;
                }
                let result = read_file(fs, import, destination, item, &mut buffer);
                if sender.send((index, result)).is_err() {
                    break;
                }
            }
        });
        let result = (|| {
            for (index, result) in &receiver {
                if halt.load(Ordering::Relaxed) {
                    // The `.part` goes with it; the file stays pending.
                    continue;
                }
                let record = &items[index].record;
                let settled = match result {
                    Ok(FromCard::Part(part)) => {
                        database.mark_copied(record.id, part.sha1())?;
                        let sha1 = part.sha1().to_owned();
                        placing.place(index, part).map(|placed| (placed, sha1))
                    }
                    Ok(FromCard::Sum(sum)) => placing.settle_sum(index, sum),
                    Err(e) => Err(e),
                };
                match settled {
                    Ok((placed, sha1)) => database.mark_verified(
                        record.id,
                        &placed.target.to_string_lossy(),
                        &sha1,
                        placed.duplicate,
                        (!placed.time_kept).then_some(ISSUE_TIME),
                    )?,
                    Err(CopyError::Source(_)) if !fs.source_present(source_root) => {
                        // The card is gone: a resume takes it from here.
                        halt.store(true, Ordering::Relaxed);
                    }
                    Err(error @ CopyError::NoSpace) => {
                        halt.store(true, Ordering::Relaxed);
                        database.mark_error(record.id, &issue_of(&error))?;
                    }
                    Err(error) => database.mark_error(record.id, &issue_of(&error))?,
                }
            }
            Ok(())
        })();
        // Whatever happened, the first stage stops and its files go.
        halt.store(true, Ordering::Relaxed);
        drop(receiver);
        result
    });
    written?;

    let outcome = outcome_of(database, import, destination)?;
    let state = if outcome.pending > 0 {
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
        interrupted: outcome.pending > 0,
        ..outcome
    })
}

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// Counts the states of the files and checks that each verified one has
/// its copy, of its size (PLAN.md 4.5).
pub fn outcome_of(
    database: &Database,
    import: i64,
    destination: &Path,
) -> Result<Outcome, DbError> {
    let mut outcome = Outcome::default();
    for file in database.files(import)? {
        match file.state {
            FileState::Pending | FileState::Copied => outcome.pending += 1,
            FileState::Error => outcome.errors += 1,
            FileState::Verified | FileState::Uploaded | FileState::DeletedFromCard => {
                outcome.verified += 1;
                outcome.duplicates += usize::from(file.duplicate);
                outcome.warnings += usize::from(file.error.is_some());
                let copy = fs::metadata(destination.join(&file.target_path));
                if !copy.is_ok_and(|m| m.is_file() && m.len() == file.size) {
                    outcome.missing.push(file.target_path);
                }
            }
        }
    }
    Ok(outcome)
}

#[cfg(test)]
mod card_test;
#[cfg(test)]
mod tests;
