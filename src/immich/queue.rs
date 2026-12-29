// SPDX-License-Identifier: GPL-3.0-or-later

//! A pass over the files that wait for their upload (D52): what the server
//! has is asked first, so that nothing goes twice, whatever broke off the
//! pass before. Then the rest goes in its order, two files at a time (D88),
//! from the copies on disk. Each upload has a thread of its own; the
//! database stays with the thread of the pass.

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;
use std::panic::resume_unwind;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, mpsc};
use std::thread::ScopedJoinHandle;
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
/// How many files go at once (D88): for most of the time of a file the
/// server writes it down before it answers.
const AT_ONCE: usize = 2;
/// When a file that could not go, or a pass that the server or the network
/// broke off, is tried again. A file then only after a start of the
/// program, the return of the network or “Upload Now”; a pass every five
/// minutes, as long as the server does not answer (D89).
const RETRIES: [Duration; 3] = [Duration::from_secs(10), Duration::from_secs(60), LAST_RETRY];
pub(crate) const LAST_RETRY: Duration = Duration::from_secs(300);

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

/// How the server begins its refusal of files it does not have.
const NOT_FOUND: &str = "Not found";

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
    /// This one of them went, or could not.
    File(i64),
    /// Files on the server were added to their albums, and pairs stacked.
    Sorted,
    /// So many bytes went since the pass started, in this time, and so
    /// many of them of each file under way.
    Sent {
        bytes: u64,
        time: Duration,
        files: Vec<UnderWay>,
    },
    Over(Result<Pass, DbError>),
}

/// A file on its way to the server.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct UnderWay {
    pub(crate) file: i64,
    pub(crate) import: i64,
    /// Its bytes that went so far.
    pub(crate) sent: u64,
}

/// Where a pass tells how it goes, and what stops it.
pub(crate) struct Reporter<'a> {
    stop: &'a AtomicBool,
    /// Set, the pass ends after the files under way (D78).
    ends: Option<&'a AtomicBool>,
    tell: &'a dyn Fn(Event),
    started: Instant,
    /// The bytes of the files that are over.
    bytes: Cell<u64>,
    /// The bytes told last, and when.
    told: Cell<(u64, Instant)>,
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
            told: Cell::new((0, now)),
        }
    }

    /// The pass ends after the files under way once `ends` is set: the
    /// server or its key changed (D78).
    pub(crate) fn ending(mut self, ends: &'a AtomicBool) -> Self {
        self.ends = Some(ends);
        self
    }

    /// It is told to stop, or to end before the next file.
    fn ends(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
            || self.ends.is_some_and(|ends| ends.load(Ordering::Relaxed))
    }

    /// Tells the bytes on their way, of each of `files` under way, once in a
    /// while when there are more of them.
    fn sent(&self, files: Vec<UnderWay>) {
        let bytes = self.bytes.get() + files.iter().map(|file| file.sent).sum::<u64>();
        let (before, at) = self.told.get();
        if bytes > before && at.elapsed() >= TOLD_EVERY {
            self.told.set((bytes, Instant::now()));
            let time = self.started.elapsed();
            (self.tell)(Event::Sent { bytes, time, files });
        }
    }
}

/// What the upload of one file, on its thread, is asked and tells.
struct OfFile<'a> {
    stop: &'a AtomicBool,
    sent: &'a AtomicU64,
    /// When the last of its bytes went.
    last: Cell<Instant>,
}

impl Watch for OfFile<'_> {
    fn stops(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    fn sent(&self, bytes: u64) {
        self.sent.fetch_add(bytes, Ordering::Relaxed);
        self.last.set(Instant::now());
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
    /// RAW+JPG pairs made stacks, and why others are not (D109).
    pub(crate) stacked: u64,
    pub(crate) stacks: Option<ImmichError>,
    pub(crate) ended: Ended,
    /// When the next file that could not go is tried again by itself.
    pub(crate) next: Option<Duration>,
    pub(crate) pace: Pace,
}

/// How fast the files sent went, for the log (D88).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Pace {
    pub(crate) files: u32,
    pub(crate) bytes: u64,
    /// While files went, without the questions and the albums.
    pub(crate) time: Duration,
    /// From the last byte of a file to the answer of the server: of all the
    /// files together, and the longest.
    pub(crate) waited: Duration,
    pub(crate) longest: Duration,
}

impl Pace {
    fn add(&mut self, bytes: u64, waited: Duration) {
        self.files += 1;
        self.bytes += bytes;
        self.waited += waited;
        self.longest = self.longest.max(waited);
    }
}

impl fmt::Display for Pace {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let megabytes = self.bytes as f64 / 1e6;
        let seconds = self.time.as_secs_f64();
        write!(
            f,
            "{megabytes:.1} MB in {seconds:.1} s, {:.1} MB/s, {AT_ONCE} files at once; \
             waited for the server {} ms a file on average, {} ms at most",
            megabytes / seconds.max(0.001),
            (self.waited / self.files.max(1)).as_millis(),
            self.longest.as_millis()
        )
    }
}

/// When a pass that ended with `error`, the `tries`-th in a row, is tried
/// again by itself: as the server says, or later each time up to the last
/// delay.
pub(crate) fn retry_in(tries: usize, error: &ImmichError) -> Duration {
    let delay = RETRIES[tries.min(RETRIES.len() - 1)];
    match error {
        ImmichError::Busy {
            retry_after: Some(after),
            ..
        } => delay.max(*after),
        _ => delay,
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

/// Before the status and the message of a refusal, in the error of a file.
pub(crate) const REFUSED: &str = "refused: ";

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
            Meaning::File(format!("{REFUSED}{status} {message}"))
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
        stacked: 0,
        stacks: None,
        ended: Ended::Done,
        next: None,
        pace: Pace::default(),
    };
    pass.ended = upload_due(database, client, server, reporter, now, &mut pass)?;
    pass.next = waiting(database, server)?
        .iter()
        .filter(|u| u.tries > 0)
        .filter_map(|u| due(u.tries, u.tried_at))
        .min()
        .map(|at| Duration::from_secs(u64::try_from(at - now).unwrap_or(0).max(1)));
    Ok(pass)
}

/// The files that wait for `server`, but not those of a folder that is
/// away, as on a disk unplugged: they wait for it (D91).
fn waiting(database: &Database, server: &Address) -> Result<Vec<Upload>, DbError> {
    let mut uploads = database.waiting_uploads(server.as_str())?;
    let mut away = HashMap::new();
    uploads.retain(|u| {
        !*away
            .entry(u.import)
            .or_insert_with(|| !u.destination.is_dir())
    });
    Ok(uploads)
}

fn upload_due(
    database: &Database,
    client: &Client,
    server: &Address,
    reporter: &Reporter<'_>,
    now: i64,
    pass: &mut Pass,
) -> Result<Ended, DbError> {
    let mut uploads = waiting(database, server)?;
    uploads.retain(|u| due(u.tries, u.tried_at).is_some_and(|at| at <= now));
    if uploads.is_empty()
        && database.files_for_albums(server.as_str())?.is_empty()
        && database.pairs_to_stack(server.as_str())?.is_empty()
    {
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
    let mut sort = |pass: &mut Pass| {
        let ended = fill_albums(database, client, server, &mut albums, pass)?;
        if ended.is_some() {
            return Ok(ended);
        }
        make_stacks(database, client, server, reporter, pass)
    };
    if let Some(ended) = sort(pass)? {
        return Ok(ended);
    }
    for portion in uploads.chunks(ASKED) {
        let ended = upload_portion(database, client, server, portion, reporter, now, pass)?;
        // Full, the server can still sort what it has.
        if !matches!(ended, None | Some(Ended::Blocked(ImmichError::NoSpace))) {
            return Ok(ended.unwrap_or(Ended::Done));
        }
        if let Some(ended) = sort(pass)? {
            return Ok(ended);
        }
        (reporter.tell)(Event::Sorted);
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
    let begun = Instant::now();
    let sent: Vec<AtomicU64> = portion.iter().map(|_| AtomicU64::new(0)).collect();
    let files = Files {
        database,
        server,
        reporter,
        now,
    };
    let (over, overs) = mpsc::channel();
    let ended = std::thread::scope(|scope| {
        let mut waiting = portion.iter().zip(known).enumerate().peekable();
        let mut under_way: Vec<(usize, ScopedJoinHandle<'_, Answer>)> = Vec::new();
        let mut ended = None;
        loop {
            while ended.is_none() && under_way.len() < AT_ONCE {
                // Two copies of the same bytes go one after the other.
                let apart = |upload: &Upload| {
                    (under_way.iter()).all(|(other, _)| portion[*other].sha1 != upload.sha1)
                };
                let Some((place, (upload, known))) = waiting.next_if(|(_, (u, _))| apart(u)) else {
                    break;
                };
                if reporter.ends() {
                    ended = Some(Ended::Stopped);
                } else if known == Known::New {
                    let upload = files.as_now(upload)?;
                    let over = Over(&over, place);
                    let of_file = OfFile {
                        stop: reporter.stop,
                        sent: &sent[place],
                        last: Cell::new(Instant::now()),
                    };
                    under_way.push((
                        place,
                        scope.spawn(move || {
                            let _over = over;
                            let answer = client.upload(&upload, &of_file);
                            (answer, of_file.last.get().elapsed())
                        }),
                    ));
                } else {
                    files.known(upload, known, pass)?;
                }
            }
            if under_way.is_empty() {
                return Ok(ended);
            }
            let place = overs.recv_timeout(TOLD_EVERY).ok();
            let of = |place: usize| sent[place].load(Ordering::Relaxed);
            if let Some(at) = under_way.iter().position(|(p, _)| Some(*p) == place) {
                let (place, upload) = under_way.remove(at);
                let answer = (upload.join()).unwrap_or_else(|panic| resume_unwind(panic));
                reporter.bytes.set(reporter.bytes.get() + of(place));
                let end = files.answered(&portion[place], answer, pass)?;
                // The first that ends the pass says how.
                ended = ended.or(end);
            }
            reporter.sent(
                (under_way.iter())
                    .map(|(place, _)| UnderWay {
                        file: portion[*place].file,
                        import: portion[*place].import,
                        sent: of(*place),
                    })
                    .collect(),
            );
        }
    });
    pass.pace.time += begun.elapsed();
    ended
}

/// The answer to an upload, and how long the server took with it once it
/// had the last byte.
type Answer = (Result<Sent, NotSent>, Duration);

/// Tells the pass that the upload of the file at this place is over, however
/// its thread ended.
struct Over<'a>(&'a mpsc::Sender<usize>, usize);

impl Drop for Over<'_> {
    fn drop(&mut self) {
        // The pass may have gone with an error of the database.
        let _ = self.0.send(self.1);
    }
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

/// Makes stacks of the RAW+JPG pairs on the server that are to be ones
/// (D109). An error that stays is told with the pass and holds no upload
/// back, as with the albums; how the pass ends, when it does here.
fn make_stacks(
    database: &Database,
    client: &Client,
    server: &Address,
    reporter: &Reporter<'_>,
    pass: &mut Pass,
) -> Result<Option<Ended>, DbError> {
    if pass.stacks.is_some() {
        return Ok(None);
    }
    for pair in database.pairs_to_stack(server.as_str())? {
        if reporter.ends() {
            return Ok(Some(Ended::Stopped));
        }
        let [photo, raw] = &pair.assets;
        match client.stack(photo, raw) {
            Ok(()) => pass.stacked += 1,
            // One of the two was taken out of the server since.
            Err(ImmichError::Refused { status, message })
                if status == 400 && message.starts_with(NOT_FOUND) =>
            {
                glib::g_message!("harvest", "Immich: a pair is not stacked: {message}");
            }
            Err(error) => match meaning(&error) {
                Meaning::Later => return Ok(Some(Ended::Later(error))),
                Meaning::File(_) | Meaning::Blocked => {
                    pass.stacks = Some(error);
                    return Ok(None);
                }
            },
        }
        database.mark_stacked(&pair)?;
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

/// Writes down how each file of a pass went, and tells it.
struct Files<'a> {
    database: &'a Database,
    server: &'a Address,
    reporter: &'a Reporter<'a>,
    now: i64,
}

impl Files<'_> {
    /// The file with its copy where it is now: names may change while
    /// files wait in a pass (D63).
    fn as_now(&self, upload: &Upload) -> Result<Upload, DbError> {
        let copy = self.database.copy_of(upload.file)?;
        Ok(Upload {
            copy: copy.unwrap_or_else(|| upload.copy.clone()),
            ..upload.clone()
        })
    }

    /// The server has the file, or takes none of its kind.
    fn known(&self, upload: &Upload, known: Known, pass: &mut Pass) -> Result<(), DbError> {
        let Known::There { asset, trashed } = known else {
            return self.failed(upload, UNSUPPORTED, pass);
        };
        let already = true;
        self.done(upload, &Sent { asset, already }, trashed, pass)
    }

    /// What became of an upload; how the pass ends, when it does with this
    /// file.
    fn answered(
        &self,
        upload: &Upload,
        (answer, waited): Answer,
        pass: &mut Pass,
    ) -> Result<Option<Ended>, DbError> {
        let error = match answer {
            Ok(sent) => {
                glib::g_debug!(
                    "harvest",
                    "Immich: file {}, {} bytes: waited for the server {} ms",
                    upload.file,
                    upload.size,
                    waited.as_millis()
                );
                pass.pace.add(upload.size, waited);
                self.done(upload, &sent, false, pass)?;
                return Ok(None);
            }
            Err(NotSent::Copy(broken)) => {
                let why = match broken {
                    Broken::Stopped => None,
                    Broken::Missing => Some(MISSING),
                    Broken::Unreadable => Some(UNREADABLE),
                    Broken::Sidecar => Some(SIDECAR),
                    Broken::Changed => Some(CHANGED),
                };
                // Told to stop for a rename, the pass may look for the copy
                // under its old name (D110), and the disk may have been
                // unplugged since the pass began (D91): the file waits.
                let stopped = self.reporter.ends();
                let why = why.filter(|_| !stopped && upload.destination.is_dir());
                let Some(why) = why else {
                    (self.reporter.tell)(Event::File(upload.file));
                    return Ok(stopped.then_some(Ended::Stopped));
                };
                self.failed(upload, why, pass)?;
                return Ok(None);
            }
            Err(NotSent::Server(error)) => error,
        };
        if let Meaning::File(why) = meaning(&error) {
            self.failed(upload, &why, pass)?;
            return Ok(None);
        }
        (self.reporter.tell)(Event::File(upload.file));
        let ended = ended_by(error);
        if let Ended::Later(_) = &ended {
            // One that the server or the way to it cannot take must not
            // hold back the others, nor be tried without end.
            (self.database).upload_tried(self.server.as_str(), upload.file, self.now)?;
        }
        Ok(match ended {
            // The server stumbles over this file; the others may go.
            Ended::Later(ImmichError::Busy { status: 500, .. }) => None,
            ended => Some(ended),
        })
    }

    fn done(
        &self,
        upload: &Upload,
        sent: &Sent,
        trashed: bool,
        pass: &mut Pass,
    ) -> Result<(), DbError> {
        if sent.already {
            pass.already += 1;
        } else {
            pass.sent += 1;
        }
        self.database.upload_done(
            self.server.as_str(),
            upload.file,
            &Uploaded {
                asset: &sent.asset,
                already: sent.already,
                trashed,
            },
        )?;
        (self.reporter.tell)(Event::File(upload.file));
        Ok(())
    }

    fn failed(&self, upload: &Upload, why: &str, pass: &mut Pass) -> Result<(), DbError> {
        pass.failed += 1;
        glib::g_message!("harvest", "Immich: a file is not uploaded: {why}");
        (self.database).upload_failed(self.server.as_str(), upload.file, why)?;
        (self.reporter.tell)(Event::File(upload.file));
        Ok(())
    }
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
