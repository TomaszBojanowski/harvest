// SPDX-License-Identifier: GPL-3.0-or-later

//! A pass over the files that wait for their upload (D52): what the server
//! has is asked first, so that nothing goes twice, whatever broke off the
//! pass before. Then the rest goes file by file, from the copies on disk.

use std::cell::Cell;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use gtk::glib;

use super::client::{Known, NotSent, Sent};
use super::multipart::{Broken, Watch};
use super::{Address, ApiKey, Client, ImmichError};
use crate::db::{Database, DbError, Upload, Uploaded};

/// How many files the server is asked about at once.
const ASKED: usize = 500;
/// When a file that could not go, or a pass that the server or the network
/// broke off, is tried again; then only after a start of the program, the
/// return of the network or “Upload Now”.
const RETRIES: [Duration; 3] = [
    Duration::from_secs(10),
    Duration::from_secs(60),
    Duration::from_secs(300),
];

/// Why a file was not uploaded, in the database.
pub const MISSING: &str = "missing";
pub const CHANGED: &str = "changed";
pub const UNREADABLE: &str = "unreadable";
pub const UNSUPPORTED: &str = "unsupported";
pub const TOO_LARGE: &str = "too_large";

/// How often the bytes on their way are told.
const TOLD_EVERY: Duration = Duration::from_millis(200);

/// How a pass goes on.
#[derive(Debug)]
pub enum Event {
    /// So many files are due.
    Started(usize),
    /// One of them went, or could not.
    File,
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
pub struct Reporter<'a> {
    stop: &'a AtomicBool,
    tell: &'a dyn Fn(Event),
    started: Instant,
    bytes: Cell<u64>,
    file: Cell<i64>,
    of_file: Cell<u64>,
    told: Cell<Instant>,
}

impl<'a> Reporter<'a> {
    pub fn new(stop: &'a AtomicBool, tell: &'a dyn Fn(Event)) -> Self {
        let now = Instant::now();
        Self {
            stop,
            tell,
            started: now,
            bytes: Cell::new(0),
            file: Cell::new(0),
            of_file: Cell::new(0),
            told: Cell::new(now),
        }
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
pub enum Ended {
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
pub struct Pass {
    /// Files sent, and files the server had already, in its trash too.
    pub sent: u64,
    pub already: u64,
    pub failed: u64,
    pub ended: Ended,
    /// When the next file that could not go is tried again by itself.
    pub next: Option<Duration>,
}

/// When a pass that ended with `error`, the `tries`-th in a row, is tried
/// again by itself: as the server says, or later each time, then no more.
pub fn retry_in(tries: usize, error: &ImmichError) -> Option<Duration> {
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

/// The time now, as the database keeps it.
pub fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|since| i64::try_from(since.as_secs()).ok())
        .unwrap_or(0)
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
pub fn run(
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
    if uploads.is_empty() {
        return Ok(Ended::Done);
    }
    (reporter.tell)(Event::Started(uploads.len()));
    // It may be another one than when it was set.
    if let Err(error) = client.version() {
        return Ok(ended_by(error));
    }
    for portion in uploads.chunks(ASKED) {
        if reporter.stops() {
            return Ok(Ended::Stopped);
        }
        let sums: Vec<&str> = portion.iter().map(|u| u.sha1.as_str()).collect();
        let known = match client.known(&sums) {
            Ok(known) => known,
            Err(error) => return Ok(ended_by(error)),
        };
        for (upload, known) in portion.iter().zip(known) {
            if reporter.stops() {
                return Ok(Ended::Stopped);
            }
            reporter.begin(upload.file);
            let ended = settle(database, client, upload, known, reporter, pass)?;
            (reporter.tell)(Event::File);
            if let Some(Ended::Later(_)) = &ended {
                // One that the server or the way to it cannot take must not
                // hold back the others, nor be tried without end.
                database.upload_tried(upload.file, now)?;
            }
            match ended {
                // The server stumbles over this file; the others may go.
                None | Some(Ended::Later(ImmichError::Busy { status: 500, .. })) => {}
                Some(ended) => return Ok(ended),
            }
        }
    }
    Ok(Ended::Done)
}

/// Uploads one file, unless the server has it, and writes down how it went;
/// how the pass ends, when it does with this file.
fn settle(
    database: &Database,
    client: &Client,
    upload: &Upload,
    known: Known,
    reporter: &Reporter<'_>,
    pass: &mut Pass,
) -> Result<Option<Ended>, DbError> {
    let mut fail = |why: &str| {
        pass.failed += 1;
        glib::g_message!("harvest", "Immich: a file is not uploaded: {why}");
        database.upload_failed(upload.file, why)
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
pub fn start(
    database: PathBuf,
    server: Address,
    key: ApiKey,
    stop: Arc<AtomicBool>,
) -> async_channel::Receiver<Event> {
    let (sender, receiver) = async_channel::unbounded();
    std::thread::spawn(move || {
        let client = Client::new(server.clone(), key);
        // The window may be gone.
        let tell = |event| drop(sender.send_blocking(event));
        let reporter = Reporter::new(&stop, &tell);
        let pass = Database::open(&database)
            .and_then(|db| run(&db, &client, &server, &reporter, unix_now()));
        tell(Event::Over(pass));
    });
    receiver
}

#[cfg(test)]
mod tests;
