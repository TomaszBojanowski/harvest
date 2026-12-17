// SPDX-License-Identifier: GPL-3.0-or-later

//! A pass over the files that wait for their upload (D52): what the server
//! has is asked first, so that nothing goes twice, whatever broke off the
//! pass before. Then the rest goes file by file, from the copies on disk.

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use gtk::glib;

use super::client::{Added, Known, NotSent, Sent};
use super::multipart::{Broken, Watch};
use super::{Address, ApiKey, Client, ImmichError};
use crate::dates::LocalTime;
use crate::db::{Database, DbError, ForAlbum, Upload, Uploaded};
use crate::pattern::AlbumName;

/// How many files the server is asked about at once.
pub(crate) const ASKED: usize = 500;
/// When a file that could not go, or a pass that the server or the network
/// broke off, is tried again; then only after a start of the program, the
/// return of the network or “Upload Now”.
const RETRIES: [Duration; 3] = [
    Duration::from_secs(10),
    Duration::from_secs(60),
    Duration::from_secs(300),
];

/// Why a file was not uploaded, in the database.
pub(crate) const MISSING: &str = "missing";
pub(crate) const CHANGED: &str = "changed";
pub(crate) const UNREADABLE: &str = "unreadable";
pub(crate) const SIDECAR: &str = "sidecar";
pub(crate) const UNSUPPORTED: &str = "unsupported";
pub(crate) const TOO_LARGE: &str = "too_large";
/// Uploaded once, the file was not on the server, or in its trash, when that
/// was asked again before a deletion from the card (D87).
pub(crate) const GONE: &str = "gone";
pub(crate) const IN_TRASH: &str = "in_trash";

/// How often the bytes on their way are told.
const TOLD_EVERY: Duration = Duration::from_millis(200);

/// How a pass goes on.
#[derive(Debug)]
pub(crate) enum Event {
    /// So many files are due, of these imports.
    Started {
        files: usize,
        imports: BTreeSet<i64>,
    },
    /// One of them went, or could not.
    File,
    /// Files on the server were added to their albums.
    Album,
    /// So many bytes went since the pass started, in this time, and so
    /// many of them of the file under way.
    Sent {
        bytes: u64,
        time: Duration,
        file: i64,
        of_file: u64,
    },
    Over(Result<Pass, DbError>),
}

/// Where a pass tells how it goes, and what stops it.
pub(crate) struct Reporter<'a> {
    stop: &'a AtomicBool,
    /// Set, the pass ends after the file under way (D78).
    ends: Option<&'a AtomicBool>,
    tell: &'a dyn Fn(Event),
    started: Instant,
    bytes: Cell<u64>,
    file: Cell<i64>,
    of_file: Cell<u64>,
    told: Cell<Instant>,
}

impl<'a> Reporter<'a> {
    pub(crate) fn new(stop: &'a AtomicBool, tell: &'a dyn Fn(Event)) -> Self {
        let now = Instant::now();
        Self {
            stop,
            ends: None,
            tell,
            started: now,
            bytes: Cell::new(0),
            file: Cell::new(0),
            of_file: Cell::new(0),
            told: Cell::new(now),
        }
    }

    /// The pass ends after the file under way once `ends` is set: the
    /// server or its key changed (D78).
    pub(crate) fn ending(mut self, ends: &'a AtomicBool) -> Self {
        self.ends = Some(ends);
        self
    }

    /// It is told to stop, or to end before the next file.
    fn ends(&self) -> bool {
        self.stops() || self.ends.is_some_and(|ends| ends.load(Ordering::Relaxed))
    }

    /// The file `file` is under way from now on.
    fn begin(&self, file: i64) {
        self.file.set(file);
        self.of_file.set(0);
    }
}

impl Watch for Reporter<'_> {
    fn stops(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    fn sent(&self, bytes: u64) {
        self.bytes.set(self.bytes.get() + bytes);
        self.of_file.set(self.of_file.get() + bytes);
        if self.told.get().elapsed() >= TOLD_EVERY {
            self.told.set(Instant::now());
            (self.tell)(Event::Sent {
                bytes: self.bytes.get(),
                time: self.started.elapsed(),
                file: self.file.get(),
                of_file: self.of_file.get(),
            });
        }
    }
}

/// How a pass ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Ended {
    /// No file waits any more.
    Done,
    /// It was told to stop.
    Stopped,
    /// The server or the network cannot now: the rest waits.
    Later(ImmichError),
    /// Every file would fail the same way: the rest waits until something
    /// is changed.
    Blocked(ImmichError),
}

/// What a pass did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Pass {
    /// Files sent, and files the server had already, in its trash too.
    pub(crate) sent: u64,
    pub(crate) already: u64,
    pub(crate) failed: u64,
    /// Files added to their albums.
    pub(crate) added: u64,
    /// Why files on the server are not in their albums.
    pub(crate) album: Option<ImmichError>,
    pub(crate) ended: Ended,
    /// When the next file that could not go is tried again by itself.
    pub(crate) next: Option<Duration>,
}

/// When a pass that ended with `error`, the `tries`-th in a row, is tried
/// again by itself: as the server says, or later each time, then no more.
pub(crate) fn retry_in(tries: usize, error: &ImmichError) -> Option<Duration> {
    let delay = *RETRIES.get(tries)?;
    match error {
        ImmichError::Busy {
            retry_after: Some(after),
            ..
        } => Some(delay.max(*after)),
        _ => Some(delay),
    }
}

/// When a file that could not go `tries` times, the last at `tried_at`, is
/// due: one that never was tried at once, one tried too often never.
fn due(tries: usize, tried_at: Option<i64>) -> Option<i64> {
    let Some(last) = tries.checked_sub(1) else {
        return Some(0);
    };
    let delay = RETRIES.get(last)?;
    Some(tried_at.unwrap_or(0) + i64::try_from(delay.as_secs()).ok()?)
}

/// What an error means for the rest of a pass.
enum Meaning {
    /// It is about this file only.
    File(String),
    Later,
    Blocked,
}

fn meaning(error: &ImmichError) -> Meaning {
    match error {
        ImmichError::Refused { status: 413, .. } => Meaning::File(TOO_LARGE.to_owned()),
        ImmichError::Refused { status, message } => {
            Meaning::File(format!("refused: {status} {message}"))
        }
        ImmichError::Unreachable(_) | ImmichError::Busy { .. } => Meaning::Later,
        ImmichError::Certificate(_)
        | ImmichError::Redirected(_)
        | ImmichError::NotImmich(_)
        | ImmichError::TooOld(_)
        | ImmichError::BadKey
        | ImmichError::MissingPermission(_)
        | ImmichError::NoSpace => Meaning::Blocked,
    }
}

/// How a pass ends with an error that is not about one file.
fn ended_by(error: ImmichError) -> Ended {
    match meaning(&error) {
        Meaning::Later => Ended::Later(error),
        // A refusal of a question is about all of its files.
        Meaning::File(_) | Meaning::Blocked => Ended::Blocked(error),
    }
}

/// Uploads the files that wait for `server` and are due at `now`, until
/// it is told to stop.
pub(crate) fn run(
    database: &Database,
    client: &Client,
    server: &Address,
    reporter: &Reporter<'_>,
    now: i64,
) -> Result<Pass, DbError> {
    let mut pass = Pass {
        sent: 0,
        already: 0,
        failed: 0,
        added: 0,
        album: None,
        ended: Ended::Done,
        next: None,
    };
    pass.ended = upload_due(database, client, server, reporter, now, &mut pass)?;
    pass.next = database
        .waiting_uploads(server.as_str())?
        .iter()
        .filter(|u| u.tries > 0)
        .filter_map(|u| due(u.tries, u.tried_at))
        .min()
        .map(|at| Duration::from_secs(u64::try_from(at - now).unwrap_or(0).max(1)));
    Ok(pass)
}

fn upload_due(
    database: &Database,
    client: &Client,
    server: &Address,
    reporter: &Reporter<'_>,
    now: i64,
    pass: &mut Pass,
) -> Result<Ended, DbError> {
    let mut uploads = database.waiting_uploads(server.as_str())?;
    uploads.retain(|u| due(u.tries, u.tried_at).is_some_and(|at| at <= now));
    if uploads.is_empty() && database.files_for_albums(server.as_str())?.is_empty() {
        return Ok(Ended::Done);
    }
    (reporter.tell)(Event::Started {
        files: uploads.len(),
        imports: uploads.iter().map(|u| u.import).collect(),
    });
    // It may be another one than when it was set.
    if let Err(error) = client.version() {
        return Ok(ended_by(error));
    }
    let mut albums = HashMap::new();
    // Those a pass left, before the rest; then after each portion.
    let mut fill = |pass: &mut Pass| fill_albums(database, client, server, &mut albums, pass);
    if let Some(ended) = fill(pass)? {
        return Ok(ended);
    }
    for portion in uploads.chunks(ASKED) {
        let ended = upload_portion(database, client, server, portion, reporter, now, pass)?;
        // Full, the server can still sort what it has.
        if !matches!(ended, None | Some(Ended::Blocked(ImmichError::NoSpace))) {
            return Ok(ended.unwrap_or(Ended::Done));
        }
        if let Some(ended) = fill(pass)? {
            return Ok(ended);
        }
        (reporter.tell)(Event::Album);
        if let Some(ended) = ended {
            return Ok(ended);
        }
    }
    Ok(Ended::Done)
}

/// Uploads these files, unless the server has them; how the pass ends, when
/// it does with them.
fn upload_portion(
    database: &Database,
    client: &Client,
    server: &Address,
    portion: &[Upload],
    reporter: &Reporter<'_>,
    now: i64,
    pass: &mut Pass,
) -> Result<Option<Ended>, DbError> {
    if reporter.ends() {
        return Ok(Some(Ended::Stopped));
    }
    let sums: Vec<&str> = portion.iter().map(|u| u.sha1.as_str()).collect();
    let known = match client.known(&sums) {
        Ok(known) => known,
        Err(error) => return Ok(Some(ended_by(error))),
    };
    for (upload, known) in portion.iter().zip(known) {
        if reporter.ends() {
            return Ok(Some(Ended::Stopped));
        }
        reporter.begin(upload.file);
        let ended = settle(database, client, server, upload, known, reporter, pass)?;
        (reporter.tell)(Event::File);
        if let Some(Ended::Later(_)) = &ended {
            // One that the server or the way to it cannot take must not
            // hold back the others, nor be tried without end.
            database.upload_tried(server.as_str(), upload.file, now)?;
        }
        match ended {
            // The server stumbles over this file; the others may go.
            None | Some(Ended::Later(ImmichError::Busy { status: 500, .. })) => {}
            Some(ended) => return Ok(Some(ended)),
        }
    }
    Ok(None)
}

/// Adds the files on the server that are not in their albums yet, by the
/// names of the albums; `albums` are those found in this pass. An error
/// that stays is told with the pass and holds no upload back; how the pass
/// ends, when the server or the network cannot now.
fn fill_albums(
    database: &Database,
    client: &Client,
    server: &Address,
    albums: &mut HashMap<String, String>,
    pass: &mut Pass,
) -> Result<Option<Ended>, DbError> {
    if pass.album.is_some() {
        return Ok(None);
    }
    let mut named: BTreeMap<String, Vec<ForAlbum>> = BTreeMap::new();
    let mut none = Vec::new();
    for file in database.files_for_albums(server.as_str())? {
        match album_of(&file) {
            Some(name) => named.entry(name).or_default().push(file),
            None => none.push(file.file),
        }
    }
    database.mark_in_album(&none)?;
    for (name, files) in named {
        for portion in files.chunks(ASKED) {
            let added =
                album_id(client, albums, &name).and_then(|album| add(client, &album, portion));
            match added {
                Ok((there, refused)) => {
                    pass.added += there.len() as u64;
                    database.mark_in_album(&there)?;
                    if refused.is_some() {
                        pass.album = refused;
                        return Ok(None);
                    }
                }
                Err(error) => match meaning(&error) {
                    Meaning::Later => return Ok(Some(Ended::Later(error))),
                    Meaning::File(_) | Meaning::Blocked => {
                        pass.album = Some(error);
                        return Ok(None);
                    }
                },
            }
        }
    }
    Ok(None)
}

/// The name of the album `file` goes to, if any.
fn album_of(file: &ForAlbum) -> Option<String> {
    let name = AlbumName::parse(&file.album).ok().flatten()?;
    let taken = file
        .taken
        .as_deref()
        .and_then(|t| t.get(..19))
        .and_then(|t| LocalTime::from_exif(&t.replace('-', ":"), None))
        .map(|t| t.shifted(file.shift).unwrap_or(t));
    let time = match taken {
        Some(time) => time,
        // As the photo is sorted into sessions without one.
        None => LocalTime::from_unix(
            file.mtime_ns.div_euclid(1_000_000_000),
            &glib::TimeZone::local(),
        )?,
    };
    name.name(&time, file.session.as_deref().unwrap_or(""))
}

/// The album named `name`, asked once in a pass.
fn album_id(
    client: &Client,
    albums: &mut HashMap<String, String>,
    name: &str,
) -> Result<String, ImmichError> {
    if let Some(id) = albums.get(name) {
        return Ok(id.clone());
    }
    let id = client.album(name)?;
    albums.insert(name.to_owned(), id.clone());
    Ok(id)
}

/// Adds these files to `album`: those in it now, and why another is not.
fn add(
    client: &Client,
    album: &str,
    files: &[ForAlbum],
) -> Result<(Vec<i64>, Option<ImmichError>), ImmichError> {
    // Two copies of the same bytes are one file there.
    let assets: BTreeSet<&str> = files.iter().map(|f| f.asset.as_str()).collect();
    let assets: Vec<&str> = assets.into_iter().collect();
    let added: HashMap<&str, Added> = assets
        .iter()
        .copied()
        .zip(client.add_to_album(album, &assets)?)
        .collect();
    let mut there = Vec::new();
    let mut refused = None;
    for file in files {
        match &added[file.asset.as_str()] {
            // Taken out of the server since: there is nothing to add.
            Added::Yes | Added::Gone => there.push(file.file),
            Added::No(why) => {
                refused = Some(ImmichError::Refused {
                    status: 200,
                    message: why.clone(),
                });
            }
        }
    }
    Ok((there, refused))
}

/// Uploads one file, unless the server has it, and writes down how it went;
/// how the pass ends, when it does with this file.
fn settle(
    database: &Database,
    client: &Client,
    server: &Address,
    upload: &Upload,
    known: Known,
    reporter: &Reporter<'_>,
    pass: &mut Pass,
) -> Result<Option<Ended>, DbError> {
    let mut fail = |why: &str| {
        pass.failed += 1;
        glib::g_message!("harvest", "Immich: a file is not uploaded: {why}");
        database.upload_failed(server.as_str(), upload.file, why)
    };
    let (sent, trashed) = match known {
        Known::Unsupported => {
            fail(UNSUPPORTED)?;
            return Ok(None);
        }
        Known::There { asset, trashed } => {
            let already = true;
            (Sent { asset, already }, trashed)
        }
        Known::New => match client.upload(upload, reporter) {
            Ok(sent) => (sent, false),
            Err(NotSent::Copy(Broken::Stopped)) => return Ok(Some(Ended::Stopped)),
            Err(NotSent::Copy(broken)) => {
                fail(match broken {
                    Broken::Missing => MISSING,
                    Broken::Unreadable => UNREADABLE,
                    Broken::Sidecar => SIDECAR,
                    Broken::Changed | Broken::Stopped => CHANGED,
                })?;
                return Ok(None);
            }
            Err(NotSent::Server(error)) => {
                if let Meaning::File(why) = meaning(&error) {
                    fail(&why)?;
                    return Ok(None);
                }
                return Ok(Some(ended_by(error)));
            }
        },
    };
    if sent.already {
        pass.already += 1;
    } else {
        pass.sent += 1;
    }
    database.upload_done(
        server.as_str(),
        upload.file,
        &Uploaded {
            asset: &sent.asset,
            already: sent.already,
            trashed,
        },
    )?;
    Ok(None)
}

/// A pass on a thread of its own; the channel tells how it goes.
pub(crate) fn start(
    database: PathBuf,
    server: Address,
    key: ApiKey,
    stop: Arc<AtomicBool>,
    ends: Arc<AtomicBool>,
) -> async_channel::Receiver<Event> {
    let (sender, receiver) = async_channel::unbounded();
    // As std::thread::spawn, with a name.
    let thread = std::thread::Builder::new().name("uploads".into());
    let spawned = thread.spawn(move || {
        let client = Client::new(server.clone(), key);
        // The window may be gone.
        let tell = |event| drop(sender.send_blocking(event));
        let reporter = Reporter::new(&stop, &tell).ending(&ends);
        let pass = Database::open(&database)
            .and_then(|db| run(&db, &client, &server, &reporter, crate::import::unix_now()));
        tell(Event::Over(pass));
    });
    spawned.expect("failed to spawn thread");
    receiver
}

#[cfg(test)]
mod tests;
