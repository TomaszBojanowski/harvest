// SPDX-License-Identifier: GPL-3.0-or-later

//! Carrying out a plan of new names, and taking it back (PLAN.md 4.11, D62).
//!
//! The whole plan is in the database before the first file moves. With
//! names that others leave, every file first gets a name in between, hidden
//! and its own, and only then the new one. An error takes everything back; a
//! crash does so at the next start: which names the files may have then is
//! said by the phase that was written down before the first of them moved,
//! and a file is known by its number and size.

#[cfg(test)]
#[path = "run_tests.rs"]
mod tests;

use std::collections::hash_map::Entry;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::fmt;
use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use super::plan::{Move, Plan};
use super::{CannotOpen, Folder, Place};
use crate::at::Stat;
use crate::copy::{self, CopyError, Fs, RealFs};
use crate::db::{
    BegunUndo, Database, DbError, FileOfRename, NewRename, Phase, PlannedRename, RenameState,
    RenamedState,
};

/// What renaming asks of the system, that a test makes fail.
pub trait Steps: Fs {
    /// Takes away one of the two names of a file that has both.
    fn remove_name(&self, path: &Path) -> io::Result<()> {
        fs::remove_file(path)
    }

    /// The database is written next.
    fn write_down(&self) -> Result<(), DbError> {
        Ok(())
    }
}

impl Steps for RealFs {}

/// Why nothing was renamed.
#[derive(Debug)]
pub enum Why {
    /// The plan has a problem, or nothing to do.
    NotReady,
    Stopped,
    /// This file is not the one of the plan, or its new name is taken.
    Changed(PathBuf),
    /// Another one is under way there.
    Busy,
    /// An import has used numbers since they were given here.
    NumbersGone,
    /// The file system would replace files.
    CannotKeepFiles,
    File(PathBuf, io::Error),
    Database(DbError),
}

impl fmt::Display for Why {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotReady => write!(f, "the plan has a problem, or nothing to do"),
            Self::Stopped => write!(f, "stopped"),
            Self::Changed(path) => write!(f, "{} has changed", path.display()),
            Self::Busy => write!(f, "another rename is under way there"),
            Self::NumbersGone => write!(f, "the numbers are used by now"),
            Self::CannotKeepFiles => write!(f, "the file system would replace files"),
            Self::File(path, e) => write!(f, "{}: {e}", path.display()),
            Self::Database(e) => write!(f, "the database: {e}"),
        }
    }
}

impl From<DbError> for Why {
    fn from(e: DbError) -> Self {
        Self::Database(e)
    }
}

#[derive(Debug)]
pub struct Failed {
    pub why: Why,
    /// The files that could not get their old names again.
    pub left: Vec<PathBuf>,
    /// The next start tries again.
    pub again: bool,
}

#[derive(Debug)]
pub struct Done {
    pub id: i64,
    pub files: usize,
}

/// How far taking a rename back came.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TakenBack {
    pub back: usize,
    pub of: usize,
    /// The files that stay under another name than their old one.
    pub left: Vec<PathBuf>,
    /// Something could not be moved now: the next start tries again.
    pub again: bool,
}

/// Why a rename is not undone.
#[derive(Debug)]
pub enum CannotUndo {
    /// It is not done, or is undone already.
    NotDone,
    /// A later rename has moved some of its files: that one goes first.
    Newer,
    Busy,
    Open(CannotOpen),
    Database(DbError),
}

impl fmt::Display for CannotUndo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotDone => write!(f, "it is not done"),
            Self::Newer => write!(f, "a later rename has moved some of its files"),
            Self::Busy => write!(f, "another rename is under way there"),
            Self::Open(CannotOpen::Card) => write!(f, "the folder is on a card"),
            Self::Open(CannotOpen::Io(e)) => write!(f, "the folder: {e}"),
            Self::Database(e) => write!(f, "the database: {e}"),
        }
    }
}

impl From<DbError> for CannotUndo {
    fn from(e: DbError) -> Self {
        Self::Database(e)
    }
}

/// How many folders are open at a time: a program may have 1024 files.
const OPEN_FOLDERS: usize = 64;

/// The folders of a rename.
struct Folders<'a> {
    place: &'a Place,
    open: HashMap<PathBuf, Folder>,
    used: BTreeSet<PathBuf>,
}

impl<'a> Folders<'a> {
    fn new(place: &'a Place) -> Self {
        Self {
            place,
            open: HashMap::new(),
            used: BTreeSet::new(),
        }
    }

    fn get(&mut self, folder: &Path) -> io::Result<&Folder> {
        if self.open.len() >= OPEN_FOLDERS && !self.open.contains_key(folder) {
            self.open.clear();
        }
        match self.open.entry(folder.to_owned()) {
            Entry::Occupied(open) => Ok(open.into_mut()),
            Entry::Vacant(place) => {
                let opened = self.place.folder(folder)?;
                self.used.insert(folder.to_owned());
                Ok(place.insert(opened))
            }
        }
    }

    /// Everything renamed so far is on the disk.
    fn sync<S: Steps>(&mut self, steps: &S) -> io::Result<()> {
        let mut system = None;
        for path in self.used.clone() {
            let folder = self.get(&path)?;
            copy::sync_open_folder(steps, &folder.folder)?;
            if !folder.has_lasting_numbers() {
                system = Some(path);
            }
        }
        // A folder alone is not enough there (D39).
        match system {
            Some(path) => steps.sync_file_system(&self.get(&path)?.folder),
            None => Ok(()),
        }
    }
}

/// Gives the file `from` the name `to` in `folder`, and never another file's.
fn change_name<S: Steps>(steps: &S, folder: &Folder, from: &str, to: &str) -> io::Result<()> {
    let Some(before) = folder.stat(from)?.filter(|found| found.is_file) else {
        return Err(io::Error::from(io::ErrorKind::NotFound));
    };
    match steps.rename_no_replace(&folder.path(from), &folder.path(to)) {
        Err(e) if copy::unsupported(&e) => change_by_link(steps, folder, from, to),
        Err(e) => {
            // Over a network it can report an error and still have happened.
            let there = folder.stat(to)?.is_some_and(|found| found == before);
            if there && folder.stat(from)?.is_none() {
                Ok(())
            } else {
                Err(e)
            }
        }
        Ok(()) => Ok(()),
    }
}

/// The same with a second name of the file, where the file system has no
/// rename that never replaces. The file may have had others before.
fn change_by_link<S: Steps>(steps: &S, folder: &Folder, from: &str, to: &str) -> io::Result<()> {
    let (old, new) = (folder.path(from), folder.path(to));
    let before = fs::symlink_metadata(&old)?;
    let linked = steps.hard_link(&old, &new);
    let both = matches!(
        (fs::symlink_metadata(&old), fs::symlink_metadata(&new)),
        (Ok(old), Ok(new)) if (old.dev(), old.ino()) == (new.dev(), new.ino())
            && old.ino() == before.ino()
            && old.nlink() == before.nlink() + 1
    );
    match linked {
        _ if both => steps.remove_name(&old),
        Err(e) => Err(e),
        Ok(()) => Err(io::Error::other("a link is not one of the file")),
    }
}

/// What is to be renamed, and where.
pub struct Request<'a> {
    pub place: &'a Place,
    pub plan: &'a Plan,
    /// As it was typed, for the log.
    pub pattern: &'a str,
    pub now: i64,
    pub stop: &'a AtomicBool,
}

/// Carries out a plan. Every file is looked at first; after an error, or
/// when told to stop, all of them have their old names again.
pub fn run<S: Steps>(
    database: &mut Database,
    steps: &S,
    request: &Request<'_>,
    mut progress: impl FnMut(usize, usize),
) -> Result<Done, Failed> {
    let Request {
        place, plan, now, ..
    } = *request;
    let not_begun = |why| Failed {
        why,
        left: Vec::new(),
        again: false,
    };
    if !plan.can_run() {
        return Err(not_begun(Why::NotReady));
    }
    let mut folders = Folders::new(place);
    check(&mut folders, plan).map_err(not_begun)?;
    let id = write_plan(database, steps, request).map_err(not_begun)?;
    let files = plan.moves.len();
    match carry_out(database, steps, &mut folders, request, id, &mut progress) {
        Ok(()) => Ok(Done { id, files }),
        Err(why) => Err(match take_back(database, steps, place, id, now) {
            Ok(TakenBack { left, again, .. }) => Failed { why, left, again },
            Err(_) => Failed {
                again: true,
                ..not_begun(why)
            },
        }),
    }
}

fn file_error(m: &Move, e: io::Error) -> Why {
    Why::File(m.folder.join(&m.old), e)
}

/// Every file is as it was when the plan was made, and no new name is taken
/// but by a file that leaves it.
fn check(folders: &mut Folders<'_>, plan: &Plan) -> Result<(), Why> {
    let mut leaving: HashSet<(&Path, u64)> = HashSet::new();
    for m in &plan.moves {
        let folder = folders.get(&m.folder).map_err(|e| file_error(m, e))?;
        let found = folder.stat(&m.old).map_err(|e| file_error(m, e))?;
        let lasting = folder.has_lasting_numbers();
        let same = found.filter(|f| {
            f.is_file
                && (f.size, f.mtime_ns) == (m.size, m.mtime_ns)
                && (!lasting || f.inode == m.inode)
        });
        let Some(same) = same else {
            return Err(Why::Changed(m.folder.join(&m.old)));
        };
        leaving.insert((&m.folder, same.inode));
    }
    for m in &plan.moves {
        let folder = folders.get(&m.folder).map_err(|e| file_error(m, e))?;
        let taken = folder.stat(&m.new).map_err(|e| file_error(m, e))?;
        if taken.is_some_and(|found| !leaving.contains(&(m.folder.as_path(), found.inode))) {
            return Err(Why::Changed(m.folder.join(&m.new)));
        }
    }
    Ok(())
}

/// The name of a file of rename `id` that tells what its file system does.
fn probe_name(id: i64, suffix: &str) -> String {
    format!(".harvest-{id}-probe-{suffix}")
}

/// The file system of the first file can refuse to replace one (D39). The
/// rename is written down first: after a crash its files are taken away.
fn probe<S: Steps>(steps: &S, folders: &mut Folders<'_>, plan: &Plan, id: i64) -> Result<(), Why> {
    let Some(first) = plan.moves.first() else {
        return Err(Why::NotReady);
    };
    let folder = (folders.get(&first.folder)).map_err(|e| file_error(first, e))?;
    match copy::keeps_files_with(steps, |suffix| folder.path(&probe_name(id, suffix))) {
        Ok(()) => Ok(()),
        Err(CopyError::CannotKeepFiles) => Err(Why::CannotKeepFiles),
        Err(e) => Err(file_error(first, io::Error::other(e.to_string()))),
    }
}

fn write_plan<S: Steps>(
    database: &mut Database,
    steps: &S,
    request: &Request<'_>,
) -> Result<i64, Why> {
    let Request { place, plan, .. } = *request;
    let text = |path: &Path| path.to_string_lossy().into_owned();
    let files: Vec<FileOfRename> = (0_i64..)
        .zip(&plan.moves)
        .map(|(position, m)| FileOfRename {
            position,
            kit: m.kit,
            old_path: text(&place.path.join(&m.folder).join(&m.old)),
            temp_path: String::new(),
            new_path: text(&place.path.join(&m.folder).join(&m.new)),
            size: m.size,
            mtime_ns: m.mtime_ns,
            inode: m.inode,
            state: RenamedState::Planned,
        })
        .collect();
    let rename = NewRename {
        started_at: request.now,
        root: &text(&place.path),
        pattern: request.pattern,
        two_phases: plan.two_phases,
        numbers: plan.numbers,
    };
    steps.write_down()?;
    match database.plan_rename(&rename, &files)? {
        PlannedRename::Written(id) => Ok(id),
        PlannedRename::Busy => Err(Why::Busy),
        PlannedRename::NumbersGone => Err(Why::NumbersGone),
    }
}

/// The moves of the plan, written down as rename `id`.
fn carry_out<S: Steps>(
    database: &mut Database,
    steps: &S,
    folders: &mut Folders<'_>,
    request: &Request<'_>,
    id: i64,
    progress: &mut impl FnMut(usize, usize),
) -> Result<(), Why> {
    let plan = request.plan;
    probe(steps, folders, plan, id)?;
    let temp = |position: i64| format!(".harvest-{id}-{position}");
    let passes: &[RenamedState] = if plan.two_phases {
        &[RenamedState::Temp, RenamedState::Done]
    } else {
        &[RenamedState::Done]
    };
    let all = plan.moves.len() * passes.len();
    let mut moved = 0;
    for (pass, state) in passes.iter().enumerate() {
        if pass > 0 {
            steps.write_down()?;
            database.set_phase(id, Phase::In)?;
        }
        for (position, m) in (0_i64..).zip(&plan.moves) {
            if request.stop.load(Ordering::Relaxed) {
                return Err(Why::Stopped);
            }
            let (from, to) = match (state, plan.two_phases) {
                (RenamedState::Temp, _) => (m.old.clone(), temp(position)),
                (_, true) => (temp(position), m.new.clone()),
                (_, false) => (m.old.clone(), m.new.clone()),
            };
            let folder = folders.get(&m.folder).map_err(|e| file_error(m, e))?;
            change_name(steps, folder, &from, &to).map_err(|e| file_error(m, e))?;
            steps.write_down()?;
            database.set_renamed(id, position, *state)?;
            moved += 1;
            progress(moved, all);
        }
        folders
            .sync(steps)
            .map_err(|e| Why::File(PathBuf::new(), e))?;
    }
    steps.write_down()?;
    Ok(database.finish_rename(id, RenameState::Done, request.now, &[])?)
}

/// Where a file of a rename is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum At {
    Old,
    Temp,
    New,
    /// Not to be found, or another file by now.
    Gone,
}

/// A file of a rename that is taken back.
struct Back {
    file: FileOfRename,
    folder: PathBuf,
    old: String,
    temp: String,
    new: String,
    at: At,
    /// The next start may do better.
    again: bool,
}

impl Back {
    /// None of a file outside of `root`.
    fn new(file: FileOfRename, root: &Path) -> Option<Self> {
        let old = Path::new(&file.old_path);
        let name = |path: &str| Some(Path::new(path).file_name()?.to_str()?.to_owned());
        Some(Self {
            folder: old.parent()?.strip_prefix(root).ok()?.to_owned(),
            old: name(&file.old_path)?,
            temp: name(&file.temp_path)?,
            new: name(&file.new_path)?,
            file,
            at: At::Gone,
            again: false,
        })
    }

    /// The file `found` under one of its names is this one.
    fn is(&self, found: &Stat, at: At, folder: &Folder) -> bool {
        let file = &self.file;
        let same_size = found.size == file.size;
        let same_time = found.mtime_ns.abs_diff(file.mtime_ns) < folder.resolution.unsigned_abs();
        let same_number = found.inode == file.inode;
        found.is_file
            && match at {
                // No other file has this name, but the one of a database
                // that was lost.
                At::Temp if folder.has_lasting_numbers() => same_number || same_size && same_time,
                At::Temp => same_size,
                _ if folder.has_lasting_numbers() => same_number && same_size,
                _ => same_size && same_time,
            }
    }

    /// Finds the file. One that was on its way by a link has two of its names
    /// and keeps one.
    fn find<S: Steps>(&mut self, steps: &S, folder: &Folder, phase: Phase) -> io::Result<()> {
        // A file that was never away has its old name, whatever is there.
        let names: &[At] = match (phase, self.file.state) {
            (Phase::Direct, _) | (Phase::Away, RenamedState::Planned) => &[
                At::Old,
                if phase == Phase::Direct {
                    At::New
                } else {
                    At::Temp
                },
            ],
            (Phase::Away, _) => &[At::Temp, At::Old],
            (Phase::In, _) => &[At::Temp, At::New, At::Old],
        };
        let mut found: Vec<(At, Stat)> = Vec::new();
        for at in names {
            if let Some(stat) = folder.stat(self.name(*at))?
                && self.is(&stat, *at, folder)
            {
                found.push((*at, stat));
            }
        }
        self.at = found.first().map_or(At::Gone, |(at, _)| *at);
        // Only the two names that it can have in this phase.
        if let [(one, a), (other, b), ..] = &found[..]
            && names[..2].contains(one)
            && names[..2].contains(other)
            && (a.device, a.inode) == (b.device, b.inode)
        {
            // The name in between is of this rename alone. Any other second
            // name may be of someone else where renames never replace.
            let (stays, goes) = match (one, other) {
                (At::Temp, stays) => (*stays, *one),
                (stays, goes) => (*stays, *goes),
            };
            let path = folder.path(self.name(goes));
            let mine = goes == At::Temp
                || matches!(
                    steps.rename_no_replace(&path, &folder.path(self.name(stays))),
                    Err(e) if copy::unsupported(&e)
                );
            if mine && fs::symlink_metadata(&path)?.nlink() >= 2 {
                steps.remove_name(&path)?;
                self.at = stays;
            }
        }
        Ok(())
    }

    fn name(&self, at: At) -> &str {
        match at {
            At::Old | At::Gone => &self.old,
            At::Temp => &self.temp,
            At::New => &self.new,
        }
    }

    /// Where the file is, for people.
    fn path(&self) -> PathBuf {
        Path::new(&self.file.old_path).with_file_name(self.name(self.at))
    }

    /// Moves the file to another of its names.
    fn go<S: Steps>(&mut self, steps: &S, folder: &Folder, to: At) -> bool {
        match change_name(steps, folder, self.name(self.at), self.name(to)) {
            Ok(()) => {
                self.at = to;
                true
            }
            Err(e) => {
                self.again |= e.raw_os_error() != Some(libc::EEXIST);
                false
            }
        }
    }

    /// Its old name is taken: the file gets another that can be seen, the
    /// new one first.
    fn come_out<S: Steps>(&mut self, steps: &S, folder: &Folder) {
        if self.again || self.go(steps, folder, At::New) {
            return;
        }
        let (stem, ext) = super::plan::split(&self.old);
        let (stem, ext) = (stem.to_owned(), ext.to_owned());
        for n in 1..1000 {
            if self.again {
                return;
            }
            let path = Path::new(&self.file.new_path).with_file_name(format!("{stem}-{n}{ext}"));
            self.new = format!("{stem}-{n}{ext}");
            self.file.new_path = path.to_string_lossy().into_owned();
            if self.go(steps, folder, At::New) {
                return;
            }
        }
    }
}

/// Gives the files of rename `id` their old names again, from wherever it
/// got to. What cannot be moved now stays for the next start.
fn take_back<S: Steps>(
    database: &mut Database,
    steps: &S,
    place: &Place,
    id: i64,
    now: i64,
) -> Result<TakenBack, DbError> {
    let Some(rename) = database.rename(id)? else {
        return Ok(TakenBack::default());
    };
    let files = database.files_of_rename(id)?;
    let of = files.len();
    let mut folders = Folders::new(place);
    let mut backs: Vec<Back> = (files.into_iter())
        .filter(|file| !matches!(file.state, RenamedState::Failed | RenamedState::Undone))
        .filter_map(|file| Back::new(file, &place.path))
        .collect();
    for back in &mut backs {
        let found = match folders.get(&back.folder) {
            Ok(folder) => back.find(steps, folder, rename.phase),
            Err(e) => Err(e),
        };
        match found {
            // Its folder is gone, and it with it.
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(_) => back.again = true,
            Ok(()) => {}
        }
    }
    // What a crash left of finding out what the file system does: empty
    // files of this rename alone.
    let mut probed = HashSet::new();
    let mut probe_left = false;
    for back in &backs {
        if let Ok(folder) = folders.get(&back.folder)
            && probed.insert(back.folder.clone())
        {
            for name in copy::PROBES.map(|suffix| probe_name(id, suffix)) {
                if let Ok(Some(found)) = folder.stat(&name)
                    && found.is_file
                    && found.size == 0
                {
                    probe_left |= steps.remove_name(&folder.path(&name)).is_err();
                }
            }
        }
    }
    let mut each = |backs: &mut Vec<Back>, act: &dyn Fn(&mut Back, &Folder)| {
        for back in backs.iter_mut().rev() {
            if let Ok(folder) = folders.get(&back.folder) {
                act(back, folder);
            }
        }
        folders.sync(steps).is_ok()
    };
    let mut synced = true;
    if rename.phase == Phase::In {
        synced = each(&mut backs, &|back, folder| {
            if back.at == At::New {
                back.go(steps, folder, At::Temp);
            }
        });
        let stuck = backs.iter().any(|back| back.at == At::New && back.again);
        if stuck {
            // The old name of another one may be taken by one that cannot
            // be moved now: until then all of them have the new names.
            synced &= each(&mut backs, &|back, folder| {
                if back.at == At::Temp {
                    back.go(steps, folder, At::New);
                }
            });
        } else if steps.write_down().is_ok() {
            // From here on they are between the old and the one in between.
            // Without this note they are still found.
            let _ = database.set_phase(id, Phase::Away);
        }
    }
    synced &= each(&mut backs, &|back, folder| {
        let there = if rename.phase == Phase::Direct {
            At::New
        } else {
            At::Temp
        };
        if back.at == there && !back.go(steps, folder, At::Old) && there == At::Temp {
            back.come_out(steps, folder);
        }
    });

    let again = !synced || probe_left || backs.iter().any(|b| b.again || b.at == At::Temp);
    let mut taken = TakenBack {
        of,
        again,
        ..TakenBack::default()
    };
    for back in &mut backs {
        if back.at == At::Old {
            taken.back += 1;
            back.file.state = RenamedState::Undone;
        } else {
            taken.left.push(back.path());
            back.file.state = RenamedState::Failed;
        }
    }
    if !again {
        let state = if rename.was_done {
            RenameState::Undone
        } else {
            RenameState::Failed
        };
        let files: Vec<FileOfRename> = backs.into_iter().map(|b| b.file).collect();
        steps.write_down()?;
        database.finish_rename(id, state, now, &files)?;
    }
    Ok(taken)
}

/// Undoes rename `id`. A kit of which a file has been changed, moved or
/// replaced since, or whose old name is taken, stays as it is.
pub fn undo<S: Steps>(
    database: &mut Database,
    steps: &S,
    id: i64,
    now: i64,
) -> Result<TakenBack, CannotUndo> {
    let rename = database.rename(id)?.ok_or(CannotUndo::NotDone)?;
    if rename.state != RenameState::Done {
        return Err(CannotUndo::NotDone);
    }
    let root = PathBuf::from(&rename.root);
    let place = Place::open(&root).map_err(CannotUndo::Open)?;
    let files = database.files_of_rename(id)?;
    let of = files.len();
    let (kits, left): (HashSet<usize>, Vec<PathBuf>) = {
        let backs: Vec<Back> = files
            .iter()
            .filter_map(|f| Back::new(f.clone(), &root))
            .collect();
        let stay = kits_that_stay(&place, &backs);
        let left = backs.iter().filter(|b| stay.contains(&b.file.kit));
        let left = left.map(|b| PathBuf::from(&b.file.new_path)).collect();
        (stay, left)
    };
    let stay: Vec<i64> = (files.iter().filter(|f| kits.contains(&f.kit)))
        .map(|f| f.position)
        .collect();
    if stay.len() == of {
        return Ok(TakenBack {
            of,
            left,
            ..TakenBack::default()
        });
    }
    steps.write_down()?;
    match database.begin_undo(id, &stay)? {
        BegunUndo::Begun => {}
        BegunUndo::NotDone => return Err(CannotUndo::NotDone),
        BegunUndo::Newer => return Err(CannotUndo::Newer),
        BegunUndo::Busy => return Err(CannotUndo::Busy),
    }
    let mut taken = take_back(database, steps, &place, id, now)?;
    taken.left.extend(left);
    Ok(taken)
}

/// The kits that cannot go back whole: a kit that stays may hold the old
/// name of another one.
fn kits_that_stay(place: &Place, backs: &[Back]) -> HashSet<usize> {
    let mut folders = Folders::new(place);
    let mut stay: HashSet<usize> = HashSet::new();
    for back in backs {
        let unchanged = (|| -> io::Result<bool> {
            let folder = folders.get(&back.folder)?;
            let lasting = folder.has_lasting_numbers();
            Ok(folder.stat(&back.new)?.is_some_and(|found| {
                back.is(&found, At::New, folder)
                    && (!lasting || found.mtime_ns == back.file.mtime_ns)
            }))
        })();
        if !unchanged.unwrap_or(false) {
            stay.insert(back.file.kit);
        }
    }
    loop {
        // The files that leave their names, by folder and number.
        let mut leaving: HashSet<(&Path, u64)> = HashSet::new();
        for back in backs.iter().filter(|b| !stay.contains(&b.file.kit)) {
            if let Ok(folder) = folders.get(&back.folder)
                && let Ok(Some(found)) = folder.stat(&back.new)
            {
                leaving.insert((&back.folder, found.inode));
            }
        }
        let before = stay.len();
        for back in backs {
            let taken = folders
                .get(&back.folder)
                .and_then(|folder| folder.stat(&back.old))
                .map_or(true, |found| {
                    found.is_some_and(|f| !leaving.contains(&(back.folder.as_path(), f.inode)))
                });
            if taken {
                stay.insert(back.file.kit);
            }
        }
        if stay.len() == before {
            return stay;
        }
    }
}

/// A rename that the program did not finish, taken back.
#[derive(Debug)]
pub struct Recovered {
    pub root: PathBuf,
    /// None when its folder is not there, or cannot be opened.
    pub taken: Option<TakenBack>,
}

/// At the start: takes back every rename that was broken off, also one that
/// was being undone (D62).
pub fn recover<S: Steps>(
    database: &mut Database,
    steps: &S,
    now: i64,
) -> Result<Vec<Recovered>, DbError> {
    let mut recovered = Vec::new();
    for id in database.running_renames()? {
        let Some(rename) = database.rename(id)? else {
            continue;
        };
        let root = PathBuf::from(&rename.root);
        let taken = match Place::open(&root) {
            Ok(place) => Some(take_back(database, steps, &place, id, now)?),
            Err(_) => None,
        };
        recovered.push(Recovered { root, taken });
    }
    Ok(recovered)
}
