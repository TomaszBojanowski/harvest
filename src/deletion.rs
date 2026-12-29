// SPDX-License-Identifier: GPL-3.0-or-later

//! Deleting the files of an import from its card (PLAN.md 4.8, D56, D57):
//! the one thing Harvest does that cannot be undone.
//!
//! The files are those of the plan of the import, one after the other, never
//! a folder. Each is compared with the plan, and its copy is read from the
//! disk once more, before it goes; what is in doubt stays. When they may go
//! only after their upload, the Immich server is asked about all of them
//! first (D87). Everything on the
//! card is reached from its open root, no link is followed, and nothing is
//! deleted but through [`Root`], which [`guard`] keeps off real cards while
//! the app is developed; [`OpenCard`] only looks.

pub(crate) mod gate;
mod guard;
pub(crate) mod look;
mod sys;
#[cfg(test)]
mod tests;

use std::ffi::OsStr;
use std::fs::{self, File};
use std::io;
use std::ops::Deref;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gate::{Card, Facts, FileFacts, Gate, gate};

use crate::at::{self, Stat};
use crate::copy::{self, Fs, RealFs};
use crate::db::{CardFile, CardImport, Database, DbError};
use crate::immich::{Address, ApiKey, Client, ImmichError, Known, queue};
use crate::import::{same_time, unix_now};

/// The open root of a card, to look at what is there.
pub(crate) struct OpenCard {
    folder: File,
    path: PathBuf,
    /// The path without links.
    real: PathBuf,
    /// What tells it from another folder at its path.
    device: u64,
    inode: u64,
}

/// The root of a card from which files may be deleted. Nothing is deleted
/// but through it, and it is opened only where [`guard`] lets it.
pub(crate) struct Root(OpenCard);

impl Root {
    pub(crate) fn open(path: &Path) -> io::Result<Self> {
        let card = OpenCard::open(path)?;
        guard::check(path, &card.folder)?;
        Ok(Self(card))
    }
}

impl Deref for Root {
    type Target = OpenCard;

    fn deref(&self) -> &OpenCard {
        &self.0
    }
}

/// A folder of the card, reached from its root.
pub(crate) struct Folder(File);

impl OpenCard {
    pub(crate) fn open(path: &Path) -> io::Result<Self> {
        let folder = File::options()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(path)?;
        let meta = folder.metadata()?;
        Ok(Self {
            folder,
            path: path.to_owned(),
            real: path.canonicalize()?,
            device: meta.dev(),
            inode: meta.ino(),
        })
    }

    /// The card is still at its path: not unmounted, not another one.
    fn is_there(&self) -> bool {
        fs::symlink_metadata(&self.path)
            .is_ok_and(|m| (m.dev(), m.ino()) == (self.device, self.inode))
    }

    /// The folder of the file at `path`, relative to the root, and its name.
    /// `ENOTDIR` where the way there leaves the card or is none.
    fn folder_of<'a>(&self, path: &'a Path) -> io::Result<(Folder, &'a OsStr)> {
        let astray = || io::Error::from_raw_os_error(libc::ENOTDIR);
        let mut names = Vec::new();
        for part in path.components() {
            match part {
                Component::Normal(name) => names.push(name),
                _ => return Err(astray()),
            }
        }
        let name = names.pop().ok_or_else(astray)?;
        let mut folder = self.folder.try_clone()?;
        for part in names {
            folder = at::open_folder(&folder, part)?;
            // Another file system mounted in the card.
            if folder.metadata()?.dev() != self.device {
                return Err(astray());
            }
        }
        Ok((Folder(folder), name))
    }
}

/// The steps that a test makes fail.
pub(crate) trait Steps {
    fn stat(&self, folder: &Folder, name: &OsStr) -> io::Result<Stat> {
        at::stat(&folder.0, name)
    }

    /// The sum and length of the copy, read past the page cache.
    fn sum_of_copy(&self, copy: &Path, buffer: &mut [u8]) -> io::Result<(String, u64)> {
        copy::sum_on_disk(&RealFs, copy, buffer).map_err(|e| match e {
            copy::CopyError::Target(e) => e,
            other => io::Error::other(other.to_string()),
        })
    }

    /// Only with a root from which files may be deleted.
    fn unlink(&self, _: &Root, folder: &Folder, name: &OsStr) -> io::Result<()> {
        sys::unlink(&folder.0, name)
    }

    /// The folder on the disk without the file, or all of its file system
    /// where a folder cannot be synced (D39).
    fn sync(&self, folder: &Folder) -> io::Result<()> {
        copy::sync_open_folder(&RealFs, &folder.0)
    }

    /// The device of the card is there with its medium (D43); `None` when
    /// that cannot be told.
    fn is_present(&self, root: &OpenCard) -> Option<bool> {
        if !root.is_there() {
            return Some(false);
        }
        // Not on a block device: it cannot be told.
        (libc::major(root.device) != 0)
            .then(|| RealFs.device_present(root.device))
            .flatten()
    }
}

/// The steps as they are.
pub(crate) struct RealSteps;

impl Steps for RealSteps {}

/// What the Immich server says of files with these sums, in their order.
pub(crate) type Ask<'a> = dyn Fn(&[&str]) -> Result<Vec<Known>, ImmichError> + 'a;

/// What is deleted.
pub(crate) struct Request<'a> {
    pub(crate) import: i64,
    pub(crate) root: &'a Root,
    /// “Delete only after the upload”: the server is asked about every file
    /// before the first one goes (D87).
    pub(crate) after_upload: Option<&'a Ask<'a>>,
    /// The address of the Immich server of the settings.
    pub(crate) server: Option<&'a str>,
}

/// Why a deletion stopped before its end.
#[derive(Debug)]
pub(crate) enum Why {
    /// It was cancelled.
    Cancelled,
    /// The card is away: the rest can be deleted once it is back.
    CardRemoved,
    /// The copy of this file has another sum than that of the import: no
    /// file of the import is deleted any more.
    CopyChanged(PathBuf),
    /// The copy of this file is not in its place, or another file is: the
    /// rest can be deleted once it is back.
    CopyAway(PathBuf),
    /// The copy of this file could not be read.
    CopyUnreadable(PathBuf, io::Error),
    /// The card does not let the file go.
    Card(io::Error),
    /// What was deleted could not be written down.
    Database(DbError),
}

/// What a deletion did.
#[derive(Debug, Default)]
pub(crate) struct Outcome {
    /// The files deleted.
    pub(crate) deleted: usize,
    /// The files that were not on the card any more, with their copies.
    pub(crate) gone: usize,
    /// The files on the card that are not those of the plan: they stay.
    pub(crate) left: Vec<i64>,
    /// Why not all of them were looked at.
    pub(crate) stopped: Option<Why>,
}

/// Why nothing was deleted.
#[derive(Debug)]
pub(crate) enum Refused {
    Gate(Gate),
    /// The import is from a folder.
    NotACard,
    /// The root of the card cannot be opened for it.
    Card(io::Error),
    /// The server did not say whether it has the files.
    Server(ImmichError),
    Database(DbError),
}

/// What a deletion tells the window.
#[derive(Debug)]
pub(crate) enum Event {
    /// So many of so many files were looked at.
    Progress(usize, usize),
    Over(Result<Outcome, Refused>),
}

/// What is deleted, on a thread of its own.
#[derive(Clone, Debug)]
pub(crate) struct Task {
    pub(crate) import: i64,
    /// Where the card is.
    pub(crate) card: PathBuf,
    /// “Delete only after the upload”: the key of the server to ask.
    pub(crate) after_upload: Option<(Address, ApiKey)>,
    pub(crate) server: Option<String>,
}

/// Starts deleting on a thread of its own, in the database at `database`.
pub(crate) fn start(
    steps: impl Steps + Send + 'static,
    task: Task,
    database: PathBuf,
    stop: Arc<AtomicBool>,
) -> async_channel::Receiver<Event> {
    let (sender, receiver) = async_channel::unbounded();
    // As std::thread::spawn, with a name.
    let thread = std::thread::Builder::new().name("deletion".into());
    let spawned = thread.spawn(move || {
        // The window may be gone: it ends with the file under way, as
        // `stop` is set by then.
        let tell = |event| drop(sender.send_blocking(event));
        let result = Root::open(&task.card)
            .map_err(Refused::Card)
            .and_then(|root| {
                let database = Database::open(&database)?;
                let client = task.after_upload.map(|(at, key)| Client::new(at, key));
                let ask = client
                    .as_ref()
                    .map(|client| move |sums: &[&str]| client.known(sums));
                let request = Request {
                    import: task.import,
                    root: &root,
                    after_upload: ask.as_ref().map(|ask| ask as &Ask<'_>),
                    server: task.server.as_deref(),
                };
                let progress = |done, of| tell(Event::Progress(done, of));
                run(&database, &steps, &request, &stop, unix_now, progress)
            });
        tell(Event::Over(result));
    });
    spawned.expect("failed to spawn thread");
    receiver
}

impl From<DbError> for Refused {
    fn from(e: DbError) -> Self {
        Self::Database(e)
    }
}

/// The gate of `import` with its card at `root`, if it is there; none for
/// an import from a folder (D56).
pub(crate) fn gate_of(
    import: &CardImport,
    root: Option<&OpenCard>,
    after_upload: bool,
) -> Option<Gate> {
    let card = match root.filter(|root| root.is_there()) {
        None => Card::Away,
        // One that does not say is not written to.
        Some(root) if sys::is_read_only(&root.folder).unwrap_or(true) => Card::ReadOnly,
        Some(_) => Card::Writable,
    };
    import.card.then(|| {
        gate(&Facts {
            finished: import.finished,
            files: import.files.iter().map(|f| facts(f, root)).collect(),
            card,
            after_upload,
        })
    })
}

fn facts(file: &CardFile, root: Option<&OpenCard>) -> FileFacts {
    FileFacts {
        state: file.state,
        size: file.size,
        sha1: file.sha1.clone(),
        issue: file.issue.clone(),
        source_changed: file.source_changed,
        copy_in_place: copy_in_place(file, root).is_some(),
        stays: file.state.is_left() && stays(file, root),
        uploaded: file.uploaded,
        upload_failed: file.upload_failed,
    }
}

/// What is in the place of `file` on the card is not the file of the plan;
/// with the card away, or one that does not answer, as it was when it was
/// last looked at.
fn stays(file: &CardFile, root: Option<&OpenCard>) -> bool {
    match root.map(|root| on_card(&RealSteps, root, file)) {
        Some(Ok(found)) => !found.is_planned(file),
        Some(Err(e)) if is_missing(&e) => false,
        Some(Err(e)) if is_astray(&e) => true,
        Some(Err(_)) | None => file.stays,
    }
}

/// The copy of `file` when it is in its place: a plain file of the size and
/// time of its verification, not on the card itself, nor in the memory of
/// the sandbox, where it would be gone once the app closes.
fn copy_in_place(file: &CardFile, root: Option<&OpenCard>) -> Option<(u64, u64)> {
    let meta = fs::symlink_metadata(&file.copy).ok()?;
    let as_verified = meta.is_file()
        && meta.len() == file.size
        && crate::on_disk::mtime_ns(&meta).is_some_and(|t| Some(t) == file.copy_mtime_ns);
    if !as_verified {
        return None;
    }
    // Where that cannot be told, it is not taken for a copy.
    if copy::is_in_sandbox_memory(&file.copy).unwrap_or(true) {
        return None;
    }
    let copy = file.copy.canonicalize().ok()?;
    let on_card = root.is_some_and(|root| copy.starts_with(&root.real));
    (!on_card).then(|| (meta.dev(), meta.ino()))
}

/// What became of a file.
enum Fate {
    Deleted,
    Gone,
    Left,
}

/// Deletes the files of an import from its card, when its gate is open, and
/// tells after each how many were looked at. It ends with the file under
/// way once `stop` is set.
pub(crate) fn run(
    database: &Database,
    steps: &impl Steps,
    request: &Request<'_>,
    stop: &AtomicBool,
    now: impl Fn() -> i64,
    mut tell: impl FnMut(usize, usize),
) -> Result<Outcome, Refused> {
    let import = open_import(database, request)?;
    let files: Vec<&CardFile> = import.files.iter().filter(|f| f.state.is_left()).collect();
    if let Some(ask) = request.after_upload
        && !all_on_server(
            database,
            ask,
            request.server.unwrap_or_default(),
            &files,
            stop,
        )?
    {
        // Their gate is closed now, unless it was cancelled meanwhile.
        open_import(database, request)?;
        return Ok(Outcome {
            stopped: Some(Why::Cancelled),
            ..Outcome::default()
        });
    }
    database.deletion_starts(request.import, now())?;
    let mut outcome = Outcome::default();
    let mut buffer = vec![0; copy::CHUNK];
    for (done, file) in files.iter().enumerate() {
        let result = if stop.load(Ordering::Relaxed) {
            Err(Why::Cancelled)
        } else if !request.root.is_there() {
            Err(Why::CardRemoved)
        } else {
            delete(steps, request.root, file, &mut buffer)
        };
        let recorded = match result {
            Ok(Fate::Left) => {
                outcome.left.push(file.id);
                database.stays_on_card(file.id)
            }
            Ok(fate) => {
                let written = database.deleted_from_card(file.id, now());
                if written.is_ok() {
                    match fate {
                        Fate::Deleted => outcome.deleted += 1,
                        _ => outcome.gone += 1,
                    }
                }
                written
            }
            Err(why) => {
                let closed = match &why {
                    Why::CopyChanged(_) => database.copy_changed(file.id),
                    _ => Ok(()),
                };
                outcome.stopped = Some(why);
                closed
            }
        };
        if let Err(e) = recorded {
            outcome.stopped = Some(Why::Database(e));
        }
        if outcome.stopped.is_some() {
            break;
        }
        tell(done + 1, files.len());
    }
    // One whose file may be gone without a word stays begun.
    if !matches!(
        outcome.stopped,
        Some(Why::Database(_) | Why::Card(_) | Why::CardRemoved)
    ) && let Err(e) = database.deletion_ends(request.import, now())
    {
        outcome.stopped.get_or_insert(Why::Database(e));
    }
    Ok(outcome)
}

/// The import of `request`, when its gate is open.
fn open_import(database: &Database, request: &Request<'_>) -> Result<CardImport, Refused> {
    let import = database.card_import(request.import, request.server)?;
    match gate_of(&import, Some(request.root), request.after_upload.is_some()) {
        Some(Gate::Open { .. }) => Ok(import),
        Some(closed) => Err(Refused::Gate(closed)),
        None => Err(Refused::NotACard),
    }
}

/// `server` has every one of `files` now, not in its trash, asked with `ask`
/// by their sums: the database only tells what it had when they went. One
/// it does not have is written down as not uploaded; it is not uploaded by
/// itself, as it may have been deleted there on purpose (D87). False with
/// such a file, and when `stop` is set before all were asked about.
fn all_on_server(
    database: &Database,
    ask: &Ask<'_>,
    server: &str,
    files: &[&CardFile],
    stop: &AtomicBool,
) -> Result<bool, Refused> {
    let mut all = true;
    for portion in files.chunks(queue::ASKED) {
        if stop.load(Ordering::Relaxed) {
            return Ok(false);
        }
        // The gate is open: each has a sum.
        let sums: Vec<&str> = portion
            .iter()
            .map(|file| file.sha1.as_deref().unwrap_or_default())
            .collect();
        let known = ask(&sums).map_err(Refused::Server)?;
        let mut answers = known.iter();
        for file in portion {
            let why = match answers.next() {
                Some(Known::There { trashed: false, .. }) => continue,
                Some(Known::There { trashed: true, .. }) => queue::IN_TRASH,
                Some(Known::New | Known::Unsupported) | None => queue::GONE,
            };
            database.lost_on_server(server, file.id, why)?;
            all = false;
        }
    }
    Ok(all)
}

/// Deletes one file, when it is the one of the plan and its copy is the one
/// of the import.
fn delete(
    steps: &impl Steps,
    root: &Root,
    file: &CardFile,
    buffer: &mut [u8],
) -> Result<Fate, Why> {
    let found = match on_card(steps, root, file) {
        Ok(found) => Some(found),
        Err(e) if is_missing(&e) => None,
        Err(e) if is_astray(&e) => return Ok(Fate::Left),
        Err(e) => return Err(card_error(steps, root, e)),
    };
    if found.as_ref().is_some_and(|f| !f.is_planned(file)) {
        return Ok(Fate::Left);
    }
    read_copy(steps, root, file, found.as_ref(), buffer)?;
    // Away by now, what is open of it is not the card any more.
    if !root.is_there() {
        return Err(Why::CardRemoved);
    }
    let Some(found) = found else {
        return Ok(Fate::Gone);
    };
    // The copy may be a long film: what is deleted is what was compared.
    match steps.stat(&found.folder, found.name) {
        Ok(stat) if stat == found.stat => {}
        Ok(_) => return Ok(Fate::Left),
        Err(e) if is_missing(&e) => return Ok(Fate::Left),
        Err(e) => return Err(card_error(steps, root, e)),
    }
    steps
        .unlink(root, &found.folder, found.name)
        .and_then(|()| steps.sync(&found.folder))
        .map_err(|e| card_error(steps, root, e))?;
    Ok(Fate::Deleted)
}

/// A file found on the card.
struct Found<'a> {
    folder: Folder,
    name: &'a OsStr,
    stat: Stat,
}

impl Found<'_> {
    /// It is the one of the plan (D40).
    fn is_planned(&self, file: &CardFile) -> bool {
        self.stat.is_file
            && self.stat.size == file.size
            && same_time(file.mtime_ns, self.stat.mtime_ns)
    }
}

fn on_card<'a>(steps: &impl Steps, root: &OpenCard, file: &'a CardFile) -> io::Result<Found<'a>> {
    let (folder, name) = root.folder_of(Path::new(&file.source_path))?;
    let stat = steps.stat(&folder, name)?;
    Ok(Found { folder, name, stat })
}

/// Reads the copy of `file` from the disk: it has the sum of the import, is
/// in its place before and after, and is not the file on the card itself.
fn read_copy(
    steps: &impl Steps,
    root: &OpenCard,
    file: &CardFile,
    found: Option<&Found<'_>>,
    buffer: &mut [u8],
) -> Result<(), Why> {
    let away = || Why::CopyAway(file.copy.clone());
    let before = copy_in_place(file, Some(root));
    // Only another sum tells that it changed, whatever its size and time.
    let read = match fs::symlink_metadata(&file.copy) {
        Ok(meta) if meta.is_file() => steps.sum_of_copy(&file.copy, buffer),
        // A link, a folder, a pipe.
        Ok(_) => return Err(away()),
        Err(e) => Err(e),
    };
    let (sum, size) = match read {
        Ok(read) => read,
        Err(e) if is_missing(&e) => return Err(away()),
        Err(e) => return Err(Why::CopyUnreadable(file.copy.clone(), e)),
    };
    if file.sha1.as_deref() != Some(sum.as_str()) || size != file.size {
        return Err(Why::CopyChanged(file.copy.clone()));
    }
    let itself = found.is_some_and(|f| Some((f.stat.device, f.stat.inode)) == before);
    if before.is_none() || itself || copy_in_place(file, Some(root)) != before {
        return Err(away());
    }
    Ok(())
}

fn is_missing(e: &io::Error) -> bool {
    e.raw_os_error() == Some(libc::ENOENT)
}

/// The way to the file is not the one of the plan: a link, or a file in the
/// place of a folder.
fn is_astray(e: &io::Error) -> bool {
    matches!(
        e.raw_os_error(),
        Some(libc::ENOTDIR | libc::ELOOP | libc::EINVAL | libc::ENAMETOOLONG)
    )
}

/// An error of the card: it is away, or does not let the file go.
fn card_error(steps: &impl Steps, root: &OpenCard, e: io::Error) -> Why {
    if steps.is_present(root) == Some(false) {
        Why::CardRemoved
    } else {
        Why::Card(e)
    }
}

/// After a crash, or a deletion that could not write down what it did: the
/// files of `import` that are not on its card any more and have their copies
/// are written down as deleted, how many. Nothing is deleted. The card of
/// the import is at `root`.
pub(crate) fn settle(
    database: &Database,
    steps: &impl Steps,
    import: i64,
    root: &OpenCard,
    now: impl Fn() -> i64,
) -> Result<usize, DbError> {
    let found = database.card_import(import, None)?;
    let mut buffer = vec![0; copy::CHUNK];
    let (mut settled, mut known) = (0, true);
    for file in found.files.iter().filter(|f| f.state.is_left()) {
        match on_card(steps, root, file) {
            Ok(_) => {}
            Err(e) if is_missing(&e) => {
                let copy = read_copy(steps, root, file, None, &mut buffer);
                // Looked for on the card that is still there.
                if copy.is_ok() && root.is_there() {
                    database.deleted_from_card(file.id, now())?;
                    settled += 1;
                }
            }
            Err(e) => known &= is_astray(&e),
        }
    }
    // With a card that does not answer it is settled another time.
    if known && root.is_there() {
        database.deletion_ends(import, now())?;
    }
    Ok(settled)
}
