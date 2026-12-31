// SPDX-License-Identifier: GPL-3.0-or-later

//! The database of imports (PLAN.md 4.7, D34): what each import was to do
//! and how far each of its files got, so that an import can be resumed and
//! the log can be shown; the continuous counter (D35); and the photos and
//! videos on disk with the keys of their shots (D46).
//!
//! The schema grows through [`MIGRATIONS`]: `PRAGMA user_version` says how
//! many have run, each runs in a transaction, and a database from a newer
//! version of the program is left alone. Commits are synchronous: a state
//! or a reserved number that was committed survives a power cut.

mod deletion;
mod renames;
mod uploads;

use std::collections::HashMap;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use rusqlite::{Connection, OptionalExtension, Row, TransactionBehavior, params};

pub(crate) use deletion::{CardFile, CardImport};
pub(crate) use renames::{
    BegunUndo, FileOfRename, NewRename, Phase, PlannedRename, RenameListing, RenameState,
    RenamedState, real_path, temp_name,
};
pub(crate) use uploads::{FailedUpload, ForAlbum, ImportUploads, Upload, UploadTo, Uploaded};

use crate::dates::LocalTime;
use crate::session_names::NameUsed;

/// The schema, one step at a time. The position + 1 is the `user_version`
/// a step leads to.
const MIGRATIONS: [&str; 17] = [
    "CREATE TABLE imports (
        id INTEGER PRIMARY KEY,
        started_at INTEGER NOT NULL,
        finished_at INTEGER,
        source_kind TEXT NOT NULL CHECK (source_kind IN ('card', 'folder')),
        source_label TEXT NOT NULL,
        source_uuid TEXT,
        source_path TEXT NOT NULL,
        destination TEXT NOT NULL,
        pattern TEXT NOT NULL,
        state TEXT NOT NULL
            CHECK (state IN ('running', 'interrupted', 'finished', 'failed'))
    );
    CREATE TABLE files (
        id INTEGER PRIMARY KEY,
        import_id INTEGER NOT NULL REFERENCES imports (id) ON DELETE CASCADE,
        position INTEGER NOT NULL,
        shot INTEGER NOT NULL,
        source_path TEXT NOT NULL,
        size INTEGER NOT NULL,
        mtime_ns INTEGER NOT NULL,
        taken TEXT,
        camera TEXT,
        target_path TEXT NOT NULL,
        sha1 TEXT,
        state TEXT NOT NULL CHECK (state IN (
            'pending', 'copied', 'verified', 'uploaded', 'deleted_from_card', 'error'
        )),
        duplicate INTEGER NOT NULL DEFAULT 0,
        error TEXT,
        UNIQUE (import_id, position)
    );
    CREATE INDEX files_of_import ON files (import_id, state);
    CREATE INDEX files_by_sha1 ON files (sha1);
    CREATE INDEX files_by_shot ON files (size, taken, camera);",
    "CREATE TABLE counter (
        id INTEGER PRIMARY KEY CHECK (id = 1),
        next INTEGER NOT NULL CHECK (next >= 1)
    );
    INSERT INTO counter (id, next) VALUES (1, 1);",
    "ALTER TABLE imports ADD COLUMN read_bytes INTEGER;
    ALTER TABLE imports ADD COLUMN read_ms INTEGER;",
    "ALTER TABLE files ADD COLUMN source_changed INTEGER NOT NULL DEFAULT 0;",
    "ALTER TABLE files ADD COLUMN session TEXT;
    ALTER TABLE imports ADD COLUMN template TEXT;",
    // A file with no time of modification has its header still to be read;
    // the copies of earlier imports get theirs so.
    "ALTER TABLE files ADD COLUMN key TEXT;
    CREATE TABLE on_disk (
        path TEXT PRIMARY KEY,
        size INTEGER NOT NULL,
        mtime_ns INTEGER,
        key TEXT,
        sha1 TEXT
    ) WITHOUT ROWID;
    CREATE INDEX on_disk_by_key ON on_disk (key);
    INSERT OR REPLACE INTO on_disk (path, size, sha1)
        SELECT rtrim(imports.destination, '/') || '/' || files.target_path,
            files.size, files.sha1
        FROM files JOIN imports ON imports.id = files.import_id
        WHERE files.state IN ('verified', 'uploaded', 'deleted_from_card')
        ORDER BY files.id;
    DROP INDEX files_by_shot;",
    // An import over without a speed of its own had a break, or is older
    // than the speeds: its time is not known to be that of one go.
    "ALTER TABLE imports ADD COLUMN resumed INTEGER NOT NULL DEFAULT 0;
    UPDATE imports SET resumed = 1 WHERE finished_at IS NOT NULL AND read_ms IS NULL;",
    // The numbers below this one were given once, however the next one is
    // set (D67).
    "ALTER TABLE counter ADD COLUMN given INTEGER NOT NULL DEFAULT 1;
    UPDATE counter SET given = next;",
    // The uploads to an Immich server (D52); an import has the address of
    // the one it goes to.
    "ALTER TABLE imports ADD COLUMN upload_server TEXT;
    CREATE TABLE uploads (
        file_id INTEGER PRIMARY KEY REFERENCES files (id) ON DELETE CASCADE,
        server TEXT NOT NULL,
        state TEXT NOT NULL CHECK (state IN ('waiting', 'done', 'failed')),
        asset_id TEXT,
        already INTEGER NOT NULL DEFAULT 0,
        trashed INTEGER NOT NULL DEFAULT 0,
        error TEXT
    );
    CREATE INDEX uploads_of_server ON uploads (server, state);",
    // The times in a row that a file could not go, and the last of them.
    "ALTER TABLE uploads ADD COLUMN tries INTEGER NOT NULL DEFAULT 0;
    ALTER TABLE uploads ADD COLUMN tried_at INTEGER;",
    // The name of the album the files of an import go to, as it was set,
    // and whether a file is in it, or has none to go to.
    "ALTER TABLE imports ADD COLUMN upload_album TEXT;
    ALTER TABLE uploads ADD COLUMN in_album INTEGER NOT NULL DEFAULT 0;",
    // A deletion from the card under way, when all the files were deleted,
    // and when each of them was.
    "ALTER TABLE imports ADD COLUMN deleting_at INTEGER;
    ALTER TABLE imports ADD COLUMN deleted_at INTEGER;
    ALTER TABLE files ADD COLUMN deleted_at INTEGER;",
    // A file that stays on the card: there it is not the one of the plan.
    "ALTER TABLE files ADD COLUMN stays INTEGER NOT NULL DEFAULT 0;",
    // The renames of files on disk (D62): each file with its old name, the
    // one in between and the new one, written before the first of them
    // moves. The phase says between which two of them the files are: 0 the
    // old and the new, 1 the old and the one in between, 2 that and the new.
    "CREATE TABLE renames (
        id INTEGER PRIMARY KEY,
        started_at INTEGER NOT NULL,
        finished_at INTEGER,
        root TEXT NOT NULL,
        pattern TEXT NOT NULL,
        phase INTEGER NOT NULL CHECK (phase IN (0, 1, 2)),
        state TEXT NOT NULL CHECK (state IN ('running', 'done', 'undone', 'failed'))
    );
    CREATE TABLE renamed (
        rename_id INTEGER NOT NULL REFERENCES renames (id) ON DELETE CASCADE,
        position INTEGER NOT NULL,
        kit INTEGER NOT NULL,
        old_path TEXT NOT NULL,
        temp_path TEXT NOT NULL,
        new_path TEXT NOT NULL,
        size INTEGER NOT NULL,
        mtime_ns INTEGER NOT NULL,
        inode INTEGER NOT NULL,
        state TEXT NOT NULL
            CHECK (state IN ('planned', 'temp', 'done', 'undone', 'failed')),
        PRIMARY KEY (rename_id, position)
    ) WITHOUT ROWID;
    CREATE INDEX renamed_by_old_path ON renamed (old_path);",
    // The folders a rename made for its files, and those it removed once
    // they were empty, so that taking it back takes them away or makes them
    // again.
    "CREATE TABLE renamed_folders (
        rename_id INTEGER NOT NULL REFERENCES renames (id) ON DELETE CASCADE,
        path TEXT NOT NULL,
        made INTEGER NOT NULL,
        PRIMARY KEY (rename_id, path)
    ) WITHOUT ROWID;",
    // The seconds the clock of its camera was corrected by when the file was
    // imported (D79); its path goes by the time taken and these.
    "ALTER TABLE files ADD COLUMN shift INTEGER NOT NULL DEFAULT 0;",
    // Whether the RAW+JPG pairs of an import are to be stacked on the
    // server, as it was set, and whether a file still is to be in a stack
    // (D109). Those uploaded before are not.
    "ALTER TABLE imports ADD COLUMN upload_stacks INTEGER NOT NULL DEFAULT 0;
    ALTER TABLE uploads ADD COLUMN to_stack INTEGER NOT NULL DEFAULT 0;
    CREATE INDEX files_of_shot ON files (import_id, shot);",
];

/// An import counts for the speed of the next ones from this size up.
const SPEED_MIN_BYTES: i64 = 1_000_000_000;

/// How many of the latest imports the speed is the median of.
const SPEED_IMPORTS: i64 = 5;

/// How long a writer waits for another one.
const BUSY_TIMEOUT: Duration = Duration::from_secs(5);

/// Held while a connection is set up and the schema brought up to date.
static OPENING: Mutex<()> = Mutex::new(());

#[derive(Debug)]
pub(crate) enum DbError {
    Sqlite(rusqlite::Error),
    Io(io::Error),
    /// The database is of schema version `found`, newer than this program
    /// knows.
    TooNew {
        found: i64,
    },
    /// A file is not in a state the change can start from.
    WrongState {
        file: i64,
    },
    /// A number too large for SQLite.
    TooLarge(u64),
}

impl fmt::Display for DbError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Sqlite(e) => write!(f, "{e}"),
            Self::Io(e) => write!(f, "{e}"),
            Self::TooNew { found } => write!(
                f,
                "the database has schema version {found}, this program knows {}",
                MIGRATIONS.len()
            ),
            Self::WrongState { file } => write!(f, "file {file} is not in the right state"),
            Self::TooLarge(n) => write!(f, "{n} is too large for the database"),
        }
    }
}

impl std::error::Error for DbError {}

impl From<rusqlite::Error> for DbError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Sqlite(e)
    }
}

impl From<io::Error> for DbError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

/// How far an import got.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ImportState {
    Running,
    /// Stopped with files left to copy: it can be resumed.
    Interrupted,
    Finished,
}

impl ImportState {
    fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Interrupted => "interrupted",
            Self::Finished => "finished",
        }
    }

    fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "running" => Self::Running,
            "interrupted" => Self::Interrupted,
            "finished" => Self::Finished,
            _ => return None,
        })
    }
}

/// How far a file got (PLAN.md 4.7).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FileState {
    Pending,
    /// `.part` written and synced, the sum of the card known.
    Copied,
    /// The copy read back matches and has its final name.
    Verified,
    Uploaded,
    DeletedFromCard,
    Error,
}

impl FileState {
    /// The copy is in its place and was verified, whatever came after.
    pub(crate) fn has_copy(self) -> bool {
        matches!(
            self,
            Self::Verified | Self::Uploaded | Self::DeletedFromCard
        )
    }

    /// The copy was verified, and the file was not deleted from the card yet.
    pub(crate) fn is_left(self) -> bool {
        self.has_copy() && self != Self::DeletedFromCard
    }

    fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "pending" => Self::Pending,
            "copied" => Self::Copied,
            "verified" => Self::Verified,
            "uploaded" => Self::Uploaded,
            "deleted_from_card" => Self::DeletedFromCard,
            "error" => Self::Error,
            _ => return None,
        })
    }
}

/// An import about to start.
#[derive(Clone, Debug)]
pub(crate) struct NewImport {
    pub(crate) started_at: i64,
    /// `card` or `folder`.
    pub(crate) source_kind: &'static str,
    pub(crate) source_label: String,
    pub(crate) source_uuid: Option<String>,
    pub(crate) source_path: String,
    pub(crate) destination: String,
    pub(crate) pattern: String,
    /// The template of metadata, as `sidecar::Template::stored` gives it.
    pub(crate) template: Option<String>,
    /// Where its files are uploaded to.
    pub(crate) upload: Option<UploadTo>,
}

/// The path of a file, and its SHA-1 as hexadecimal digits.
pub(crate) type PathAndSum = (String, String);

/// A file of the plan of an import.
#[derive(Clone, Debug)]
pub(crate) struct NewFile {
    /// The shot it belongs to: a JPEG and its RAW file share one, and the
    /// photo and the film of a Live Photo.
    pub(crate) shot: u64,
    pub(crate) source_path: String,
    pub(crate) size: u64,
    pub(crate) mtime_ns: i64,
    /// As the camera wrote it.
    pub(crate) taken: Option<String>,
    /// The seconds its clock is corrected by (D79).
    pub(crate) shift: i64,
    pub(crate) camera: Option<String>,
    /// The key of its shot (D46).
    pub(crate) key: Option<String>,
    /// Relative to the destination.
    pub(crate) target_path: String,
    /// The name of its session, if it has one.
    pub(crate) session: Option<String>,
}

/// A file of an import as the database has it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FileRecord {
    pub(crate) id: i64,
    pub(crate) position: u64,
    pub(crate) shot: u64,
    pub(crate) source_path: String,
    pub(crate) size: u64,
    pub(crate) mtime_ns: i64,
    pub(crate) target_path: String,
    pub(crate) sha1: Option<String>,
    pub(crate) state: FileState,
    pub(crate) duplicate: bool,
    pub(crate) error: Option<String>,
    /// The file on the card is gone or differs from the plan (D40).
    pub(crate) source_changed: bool,
    pub(crate) session: Option<String>,
}

impl FileRecord {
    /// Its name on the card.
    pub(crate) fn name(&self) -> &str {
        file_name(&self.source_path)
    }
}

/// The last part of a path of the database, which has slashes.
pub(crate) fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// An import as the Log lists it (D50).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ImportListing {
    pub(crate) id: i64,
    pub(crate) started_at: i64,
    /// The seconds it took, unless it was gone on with after a break.
    pub(crate) took: Option<u64>,
    /// From a card, not a folder.
    pub(crate) card: bool,
    pub(crate) source_label: String,
    pub(crate) source_uuid: Option<String>,
    pub(crate) source_path: String,
    pub(crate) destination: String,
    pub(crate) state: ImportState,
    pub(crate) files: u64,
    /// Copied and verified, or found there already.
    pub(crate) copied: u64,
    /// Not copied: failed, left out or left when the import was ended.
    pub(crate) failed: u64,
    /// Of those, the ones to try again: not empty, left out or left (D51).
    pub(crate) to_try_again: u64,
    /// The files that wait for their upload.
    pub(crate) waiting: u64,
    /// Of the files copied.
    pub(crate) size: u64,
    /// The first file copied, for a thumbnail.
    pub(crate) photo: Option<FileRecord>,
}

impl ImportListing {
    /// From the files of an iPhone, whose UDID is the UUID of its source
    /// (D96).
    pub(crate) fn is_phone(&self) -> bool {
        self.card && (self.source_uuid.as_deref()).is_some_and(crate::phone::is_udid)
    }
}

/// A verified copy, as [`Database::mark_verified`] notes it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Verified<'a> {
    /// Relative to the destination.
    pub(crate) target_path: &'a str,
    /// The copy on disk.
    pub(crate) copy: &'a Path,
    /// When the copy was modified, if that could be read.
    pub(crate) mtime_ns: Option<i64>,
    pub(crate) sha1: &'a str,
    /// It was there before and both were read in this import (D37).
    pub(crate) duplicate: bool,
    /// What is not right with a good copy.
    pub(crate) warning: Option<&'a str>,
}

/// A photo or video on disk, with the key of its shot (D46).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DiskFile {
    pub(crate) path: String,
    pub(crate) size: u64,
    /// `None` when its header is still to be read.
    pub(crate) mtime_ns: Option<i64>,
    pub(crate) key: Option<String>,
    /// Known from an import.
    pub(crate) sha1: Option<String>,
}

/// An import left with files to copy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Unfinished {
    pub(crate) id: i64,
    pub(crate) label: String,
    pub(crate) destination: String,
}

pub(crate) struct Database {
    connection: Connection,
}

impl Database {
    /// Opens the database at `path`, making it and its folder if needed,
    /// and brings its schema up to date.
    pub(crate) fn open(path: &Path) -> Result<Self, DbError> {
        if let Some(folder) = path.parent() {
            std::fs::create_dir_all(folder)?;
        }
        let mut connection = Connection::open(path)?;
        connection.busy_timeout(BUSY_TIMEOUT)?;
        // At the first start the window, a scan and looking through the
        // photos on disk open the new database at once: one at a time it
        // turns to WAL and gets its schema once.
        let _one = OPENING.lock().unwrap_or_else(PoisonError::into_inner);
        // WAL lets the window read while an import writes.
        connection.pragma_update(None, "journal_mode", "WAL")?;
        connection.pragma_update(None, "synchronous", "FULL")?;
        connection.pragma_update(None, "foreign_keys", true)?;
        migrate(&mut connection, &MIGRATIONS)?;
        Ok(Self { connection })
    }

    /// The number the counter gives next.
    pub(crate) fn next_number(&self) -> Result<u64, DbError> {
        self.of_counter("next")
    }

    /// The numbers below this one were given once.
    pub(crate) fn given_numbers(&self) -> Result<u64, DbError> {
        self.of_counter("given")
    }

    fn of_counter(&self, column: &str) -> Result<u64, DbError> {
        let sql = format!("SELECT {column} FROM counter WHERE id = 1");
        let number: i64 = self.connection.query_row(&sql, [], |row| row.get(0))?;
        Ok(number.cast_unsigned())
    }

    /// The number the counter gives next from now on, lower too (D67).
    pub(crate) fn set_next_number(&self, next: u64) -> Result<(), DbError> {
        self.connection.execute(
            "UPDATE counter SET next = ?1 WHERE id = 1",
            params![stored(next)?],
        )?;
        Ok(())
    }

    /// Writes down an import and its files as `pending`, in one transaction
    /// with reserving `numbers` numbers of the counter (D35): `files` gets
    /// the first of them. If anything fails, neither the import nor the
    /// numbers remain.
    pub(crate) fn plan_import(
        &mut self,
        import: &NewImport,
        numbers: u64,
        files: impl FnOnce(u64) -> Vec<NewFile>,
    ) -> Result<i64, DbError> {
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let first: i64 =
            transaction.query_row("SELECT next FROM counter WHERE id = 1", [], |row| {
                row.get(0)
            })?;
        transaction.execute(
            "UPDATE counter SET next = next + ?1, given = max(given, next + ?1) WHERE id = 1",
            params![stored(numbers)?],
        )?;
        transaction.execute(
            "INSERT INTO imports (started_at, source_kind, source_label, source_uuid,
                source_path, destination, pattern, template, upload_server, upload_album,
                upload_stacks, state)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, 'running')",
            params![
                import.started_at,
                import.source_kind,
                import.source_label,
                import.source_uuid,
                import.source_path,
                import.destination,
                import.pattern,
                import.template,
                import.upload.as_ref().map(|to| &to.server),
                import.upload.as_ref().and_then(|to| to.album.as_ref()),
                import.upload.as_ref().is_some_and(|to| to.stacks),
            ],
        )?;
        let id = transaction.last_insert_rowid();
        {
            let mut insert = transaction.prepare(
                "INSERT INTO files (import_id, position, shot, source_path, size, mtime_ns,
                    taken, camera, key, target_path, session, shift, state)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, 'pending')",
            )?;
            for (position, file) in files(first.cast_unsigned()).iter().enumerate() {
                insert.execute(params![
                    id,
                    position as i64,
                    stored(file.shot)?,
                    file.source_path,
                    stored(file.size)?,
                    file.mtime_ns,
                    file.taken,
                    file.camera,
                    file.key,
                    file.target_path,
                    file.session,
                    file.shift,
                ])?;
            }
        }
        transaction.commit()?;
        Ok(id)
    }

    /// The latest import (for the tests and the tour).
    #[cfg(any(test, debug_assertions))]
    pub(crate) fn latest_import(&self) -> Result<Option<i64>, DbError> {
        Ok(self
            .connection
            .query_row("SELECT max(id) FROM imports", [], |row| row.get(0))?)
    }

    /// The name of the source of an import (debug builds, for the tour).
    #[cfg(debug_assertions)]
    pub(crate) fn rename_source(&self, import: i64, label: &str) -> Result<(), DbError> {
        self.connection.execute(
            "UPDATE imports SET source_label = ?2 WHERE id = ?1",
            params![import, label],
        )?;
        Ok(())
    }

    /// The time of the camera and the shift of each file of an import, in
    /// the order of its plan (tests).
    #[cfg(test)]
    pub(crate) fn times_of(&self, import: i64) -> Result<Vec<(Option<String>, i64)>, DbError> {
        let mut query = (self.connection)
            .prepare("SELECT taken, shift FROM files WHERE import_id = ?1 ORDER BY position")?;
        let rows = query.query_map([import], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Each camera whose clock was corrected in an import, with the seconds
    /// it was shifted by (D79). A video that names no camera has its shift
    /// from the other files, which tell of it.
    pub(crate) fn corrected_clocks(&self, import: i64) -> Result<Vec<(String, i64)>, DbError> {
        let mut query = self.connection.prepare(
            "SELECT DISTINCT camera, shift FROM files
             WHERE import_id = ?1 AND shift <> 0 AND camera IS NOT NULL
             ORDER BY camera, shift",
        )?;
        let rows = query.query_map([import], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The cameras of the photos and videos imported.
    pub(crate) fn cameras(&self) -> Result<Vec<String>, DbError> {
        let mut query = (self.connection)
            .prepare("SELECT DISTINCT camera FROM files WHERE camera IS NOT NULL")?;
        let rows = query.query_map([], |row| row.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The files of an import, in the order of its plan.
    pub(crate) fn files(&self, import: i64) -> Result<Vec<FileRecord>, DbError> {
        let mut query = self.connection.prepare(
            "SELECT id, position, shot, source_path, size, mtime_ns, target_path, sha1,
                state, duplicate, error, source_changed, session
             FROM files WHERE import_id = ?1 ORDER BY position",
        )?;
        let rows = query.query_map([import], file_record)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Every import, the latest first, with the numbers of its files: it
    /// goes through the files of all of them, so not on the main loop.
    pub(crate) fn imports(&self) -> Result<Vec<ImportListing>, DbError> {
        self.listings(None)
    }

    /// Import `import` as [`Database::imports`] lists it, through its own
    /// files alone.
    pub(crate) fn import_listing(&self, import: i64) -> Result<Option<ImportListing>, DbError> {
        Ok(self.listings(Some(import))?.pop())
    }

    fn listings(&self, only: Option<i64>) -> Result<Vec<ImportListing>, DbError> {
        // Without a number every import is asked for; `= ?1 OR ?1 IS NULL`
        // would go through all of them for one.
        let of = if only.is_some() {
            "WHERE i.id = ?1"
        } else {
            "WHERE ?1 IS NULL"
        };
        let not_again =
            (crate::import::NOT_TRIED_AGAIN.map(|issue| format!("'{issue}'"))).join(", ");
        let mut query = self.connection.prepare(&format!(
            "SELECT i.id, i.started_at,
                CASE WHEN i.resumed = 0 THEN max(i.finished_at - i.started_at, 0) END,
                i.source_kind, i.source_label,
                i.source_path, i.destination, i.state, count(f.id),
                coalesce(sum(f.state IN ('verified', 'uploaded', 'deleted_from_card')), 0),
                coalesce(sum(f.state = 'error'), 0),
                coalesce(sum(CASE WHEN f.state IN ('verified', 'uploaded', 'deleted_from_card')
                    THEN f.size END), 0), i.source_uuid,
                coalesce(sum(f.state = 'error' AND coalesce(f.error, '')
                    NOT IN ({not_again})), 0),
                coalesce(sum(u.state = 'waiting'), 0)
             FROM imports i LEFT JOIN files f ON f.import_id = i.id
                LEFT JOIN uploads u ON u.file_id = f.id
             {of}
             GROUP BY i.id ORDER BY i.started_at DESC, i.id DESC"
        ))?;
        let mut first = self.connection.prepare(
            "SELECT id, position, shot, source_path, size, mtime_ns, target_path, sha1,
                state, duplicate, error, source_changed, session
             FROM files WHERE import_id = ?1
                AND state IN ('verified', 'uploaded', 'deleted_from_card')
             ORDER BY position LIMIT 1",
        )?;
        let rows = query.query_map([only], |row| {
            let state: String = row.get(7)?;
            Ok(ImportListing {
                id: row.get(0)?,
                started_at: row.get(1)?,
                took: row.get::<_, Option<i64>>(2)?.map(i64::cast_unsigned),
                card: row.get::<_, String>(3)? == "card",
                source_label: row.get(4)?,
                source_path: row.get(5)?,
                destination: row.get(6)?,
                state: ImportState::parse(&state).ok_or_else(|| unknown_state(7))?,
                files: row.get::<_, i64>(8)?.cast_unsigned(),
                copied: row.get::<_, i64>(9)?.cast_unsigned(),
                failed: row.get::<_, i64>(10)?.cast_unsigned(),
                size: row.get::<_, i64>(11)?.cast_unsigned(),
                source_uuid: row.get(12)?,
                to_try_again: row.get::<_, i64>(13)?.cast_unsigned(),
                waiting: row.get::<_, i64>(14)?.cast_unsigned(),
                photo: None,
            })
        })?;
        let mut imports = rows.collect::<Result<Vec<_>, _>>()?;
        for import in &mut imports {
            import.photo = first.query_row([import.id], file_record).optional()?;
        }
        Ok(imports)
    }

    /// The state of `import` (tests and, in debug builds, the tour).
    #[cfg(any(test, debug_assertions))]
    pub(crate) fn import_state(&self, import: i64) -> Result<Option<ImportState>, DbError> {
        let state: Option<String> = self
            .connection
            .query_row("SELECT state FROM imports WHERE id = ?1", [import], |row| {
                row.get(0)
            })
            .optional()?;
        Ok(state.as_deref().and_then(ImportState::parse))
    }

    /// Ends or interrupts an import. `finished_at` is set unless it can
    /// still go on.
    pub(crate) fn set_import_state(
        &self,
        import: i64,
        state: ImportState,
        now: i64,
    ) -> Result<(), DbError> {
        let finished = (state == ImportState::Finished).then_some(now);
        self.connection.execute(
            "UPDATE imports SET state = ?1, finished_at = ?2 WHERE id = ?3",
            params![state.as_str(), finished, import],
        )?;
        Ok(())
    }

    /// Notes how long an import that ran from start to end without a break
    /// took to read its `bytes`.
    pub(crate) fn set_speed(&self, import: i64, bytes: u64, ms: u64) -> Result<(), DbError> {
        self.connection.execute(
            "UPDATE imports SET read_bytes = ?2, read_ms = ?3 WHERE id = ?1",
            params![import, stored(bytes)?, stored(ms)?],
        )?;
        Ok(())
    }

    /// An import is gone on with after a break: from now on it does not say
    /// how long it took, nor how fast its card is. Cut off by a crash it is
    /// found again as one to finish.
    pub(crate) fn mark_resumed(&self, import: i64) -> Result<(), DbError> {
        self.connection.execute(
            "UPDATE imports SET state = 'running', finished_at = NULL, resumed = 1
             WHERE id = ?1",
            [import],
        )?;
        Ok(())
    }

    /// Whether `import` was gone on with after a break.
    pub(crate) fn is_resumed(&self, import: i64) -> Result<bool, DbError> {
        Ok(self.connection.query_row(
            "SELECT resumed FROM imports WHERE id = ?1",
            [import],
            |row| row.get(0),
        )?)
    }

    /// What [`Database::set_speed`] noted for `import`.
    #[cfg(test)]
    pub(crate) fn import_speed(&self, import: i64) -> Result<Option<(u64, u64)>, DbError> {
        let row: (Option<i64>, Option<i64>) = self.connection.query_row(
            "SELECT read_bytes, read_ms FROM imports WHERE id = ?1",
            [import],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        Ok(row
            .0
            .zip(row.1)
            .map(|(b, m)| (b.cast_unsigned(), m.cast_unsigned())))
    }

    /// The median speed, in bytes a second, of the latest finished imports
    /// of at least 1 GB that had no break: those from the card `uuid` when
    /// there are any, otherwise from any source.
    pub(crate) fn recent_speed(&self, uuid: Option<&str>) -> Result<Option<u64>, DbError> {
        let of_card = match uuid {
            Some(uuid) => self.speeds(
                "AND source_uuid = ?3",
                params![SPEED_MIN_BYTES, SPEED_IMPORTS, uuid],
            )?,
            None => Vec::new(),
        };
        let mut speeds = if of_card.is_empty() {
            self.speeds("", params![SPEED_MIN_BYTES, SPEED_IMPORTS])?
        } else {
            of_card
        };
        speeds.sort_unstable();
        Ok(median(&speeds))
    }

    fn speeds(&self, filter: &str, values: impl rusqlite::Params) -> Result<Vec<u64>, DbError> {
        let sql = format!(
            "SELECT read_bytes, read_ms FROM imports
             WHERE state = 'finished' AND resumed = 0 AND read_ms > 0
                AND read_bytes >= ?1 {filter}
             ORDER BY id DESC LIMIT ?2"
        );
        let mut query = self.connection.prepare(&sql)?;
        let rows = query.query_map(values, |row| {
            let bytes: i64 = row.get(0)?;
            let ms: i64 = row.get(1)?;
            Ok(bytes.cast_unsigned().saturating_mul(1000) / ms.cast_unsigned())
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The `.part` of a pending file is written and synced.
    pub(crate) fn mark_copied(&self, file: i64, sha1: &str) -> Result<(), DbError> {
        self.change(
            file,
            "UPDATE files SET state = 'copied', sha1 = ?2, error = NULL
             WHERE id = ?1 AND state = 'pending'",
            params![file, sha1],
        )
    }

    /// The copy of a file read back and is in its place. It joins the
    /// photos on disk with the key of the file, in the same transaction.
    pub(crate) fn mark_verified(&self, file: i64, verified: &Verified<'_>) -> Result<(), DbError> {
        let transaction = self.connection.unchecked_transaction()?;
        self.change(
            file,
            "UPDATE files SET state = 'verified', target_path = ?2, sha1 = ?3,
                duplicate = ?4, error = ?5
             WHERE id = ?1 AND state IN ('pending', 'copied')",
            params![
                file,
                verified.target_path,
                verified.sha1,
                verified.duplicate,
                verified.warning
            ],
        )?;
        transaction.execute(
            "INSERT INTO on_disk (path, size, mtime_ns, key, sha1)
             SELECT ?2, size, ?3, key, ?4 FROM files WHERE id = ?1
             ON CONFLICT (path) DO UPDATE SET size = excluded.size,
                mtime_ns = excluded.mtime_ns, key = excluded.key, sha1 = excluded.sha1",
            params![
                file,
                verified.copy.to_string_lossy(),
                verified.mtime_ns,
                verified.sha1
            ],
        )?;
        uploads::wait(&transaction, file)?;
        transaction.commit()?;
        Ok(())
    }

    /// The paths of the photos and videos on disk with the key `key`.
    pub(crate) fn copies_of(&self, key: &str) -> Result<Vec<String>, DbError> {
        let mut query = self
            .connection
            .prepare_cached("SELECT path FROM on_disk WHERE key = ?1 ORDER BY path")?;
        let rows = query.query_map([key], |row| row.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The path and the SHA-1 of each photo and video on disk that an
    /// import verified, by its size.
    pub(crate) fn copies_by_size(&self) -> Result<HashMap<u64, Vec<PathAndSum>>, DbError> {
        let mut query = self
            .connection
            .prepare("SELECT size, path, sha1 FROM on_disk WHERE sha1 IS NOT NULL ORDER BY path")?;
        let rows = query.query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?.cast_unsigned(),
                (row.get(1)?, row.get(2)?),
            ))
        })?;
        let mut copies: HashMap<u64, Vec<_>> = HashMap::new();
        for row in rows {
            let (size, copy) = row?;
            copies.entry(size).or_default().push(copy);
        }
        Ok(copies)
    }

    /// The sums the imports read of files without a key, by size and time
    /// of modification: the path in the source, and the SHA-1.
    pub(crate) fn sums_without_key(&self) -> Result<HashMap<(u64, i64), Vec<PathAndSum>>, DbError> {
        let mut query = self.connection.prepare(
            "SELECT size, mtime_ns, source_path, sha1 FROM files
             WHERE key IS NULL AND sha1 IS NOT NULL AND source_changed = 0",
        )?;
        let rows = query.query_map([], |row| {
            Ok((
                (row.get::<_, i64>(0)?.cast_unsigned(), row.get(1)?),
                (row.get(2)?, row.get(3)?),
            ))
        })?;
        let mut sums: HashMap<_, Vec<_>> = HashMap::new();
        for row in rows {
            let (file, sum) = row?;
            sums.entry(file).or_default().push(sum);
        }
        Ok(sums)
    }

    /// Every destination of an import.
    pub(crate) fn destinations(&self) -> Result<Vec<String>, DbError> {
        let mut query = self
            .connection
            .prepare("SELECT DISTINCT destination FROM imports ORDER BY destination")?;
        let rows = query.query_map([], |row| row.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The size and the time of modification of the photos and videos on
    /// disk under the folder `root`, by path.
    pub(crate) fn photos_under(
        &self,
        root: &str,
    ) -> Result<HashMap<String, (u64, Option<i64>)>, DbError> {
        let from = format!("{}/", root.trim_end_matches('/'));
        // Right after every path that starts with `from`: '0' follows '/'.
        let to = format!("{}0", &from[..from.len() - 1]);
        let mut query = self
            .connection
            .prepare("SELECT path, size, mtime_ns FROM on_disk WHERE path >= ?1 AND path < ?2")?;
        let rows = query.query_map([from, to], |row| {
            Ok((
                row.get::<_, String>(0)?,
                (row.get::<_, i64>(1)?.cast_unsigned(), row.get(2)?),
            ))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Writes down photos and videos on disk as their headers were read, in
    /// one transaction. A sum known from an import stays while the file has
    /// the size and the time of modification it had then.
    pub(crate) fn put_on_disk(&mut self, files: &[DiskFile]) -> Result<(), DbError> {
        if files.is_empty() {
            return Ok(());
        }
        let transaction = self.connection.transaction()?;
        {
            let mut put = transaction.prepare(
                "INSERT INTO on_disk (path, size, mtime_ns, key) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT (path) DO UPDATE SET size = excluded.size,
                    mtime_ns = excluded.mtime_ns, key = excluded.key,
                    sha1 = CASE WHEN on_disk.size = excluded.size
                        AND (on_disk.mtime_ns IS NULL OR on_disk.mtime_ns = excluded.mtime_ns)
                        THEN on_disk.sha1 END",
            )?;
            for file in files {
                put.execute(params![
                    file.path,
                    stored(file.size)?,
                    file.mtime_ns,
                    file.key
                ])?;
            }
        }
        transaction.commit()?;
        Ok(())
    }

    /// Takes away the photos and videos gone from the disk, each unless
    /// its time of modification changed meanwhile; says how many went. A
    /// copy with the sum of its import stays: a disk not mounted looks like
    /// an empty folder, and its copies come back with it. Nothing takes it
    /// for there: what reads it looks for the file first.
    pub(crate) fn remove_from_disk(
        &mut self,
        gone: &[(String, Option<i64>)],
    ) -> Result<usize, DbError> {
        let transaction = self.connection.transaction()?;
        let mut removed = 0;
        {
            let mut remove = transaction.prepare(
                "DELETE FROM on_disk WHERE path = ?1 AND mtime_ns IS ?2 AND sha1 IS NULL",
            )?;
            for (path, mtime_ns) in gone {
                removed += remove.execute(params![path, mtime_ns])?;
            }
        }
        transaction.commit()?;
        Ok(removed)
    }

    /// The photos and videos on disk, by path (for the tests and the tour).
    #[cfg(any(test, debug_assertions))]
    pub(crate) fn photos_on_disk(&self) -> Result<Vec<DiskFile>, DbError> {
        let mut query = self
            .connection
            .prepare("SELECT path, size, mtime_ns, key, sha1 FROM on_disk ORDER BY path")?;
        let rows = query.query_map([], |row| {
            Ok(DiskFile {
                path: row.get(0)?,
                size: row.get::<_, i64>(1)?.cast_unsigned(),
                mtime_ns: row.get(2)?,
                key: row.get(3)?,
                sha1: row.get(4)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// A file not finished yet goes to another name, noted before it takes
    /// it, so that a resume finds the copy there.
    pub(crate) fn set_target(&self, file: i64, target_path: &str) -> Result<(), DbError> {
        self.change(
            file,
            "UPDATE files SET target_path = ?2
             WHERE id = ?1 AND state IN ('pending', 'copied')",
            params![file, target_path],
        )
    }

    /// A file that failed while the card was being pulled out is to be
    /// copied again (D43).
    pub(crate) fn reopen(&self, file: i64) -> Result<(), DbError> {
        self.change(
            file,
            "UPDATE files SET state = 'pending', error = NULL WHERE id = ?1 AND state = 'error'",
            [file],
        )
    }

    /// A file the card did not give is tried once more, its error kept
    /// until then (D43).
    pub(crate) fn retry(&self, file: i64) -> Result<(), DbError> {
        self.change(
            file,
            "UPDATE files SET state = 'pending' WHERE id = ?1 AND state = 'error'",
            [file],
        )
    }

    /// The error of a failed file becomes `issue`.
    pub(crate) fn settle(&self, file: i64, issue: &str) -> Result<(), DbError> {
        self.change(
            file,
            "UPDATE files SET error = ?2 WHERE id = ?1 AND state = 'error'",
            params![file, issue],
        )
    }

    /// What keeps a file from being finished; a resume tries again.
    pub(crate) fn note_issue(&self, file: i64, issue: &str) -> Result<(), DbError> {
        self.change(
            file,
            "UPDATE files SET error = ?2 WHERE id = ?1 AND state IN ('pending', 'copied')",
            params![file, issue],
        )
    }

    /// The template of metadata of an import, as it was stored.
    pub(crate) fn import_template(&self, import: i64) -> Result<Option<String>, DbError> {
        Ok(self.connection.query_row(
            "SELECT template FROM imports WHERE id = ?1",
            [import],
            |row| row.get(0),
        )?)
    }

    /// The session names used, the latest first, with the days of their
    /// files in the latest import that had them, by the corrected clock of
    /// the camera (D79).
    pub(crate) fn recent_sessions(&self, limit: usize) -> Result<Vec<NameUsed>, DbError> {
        let mut query = self.connection.prepare(
            "WITH latest AS (
                 SELECT session, max(import_id) AS import, max(id) AS last
                 FROM files WHERE session IS NOT NULL AND session <> ''
                 GROUP BY session ORDER BY import DESC, last DESC LIMIT ?1
             )
             SELECT latest.session, group_concat(
                 DISTINCT strftime('%Y:%m:%d', substr(taken, 1, 19), shift || ' seconds')
             )
             FROM latest JOIN files ON import_id = import AND files.session = latest.session
             GROUP BY latest.session ORDER BY import DESC, last DESC",
        )?;
        let names = query.query_map([limit as i64], |row| {
            let days: Option<String> = row.get(1)?;
            let days = days.unwrap_or_default();
            Ok(NameUsed {
                name: row.get(0)?,
                days: (days.split(','))
                    .filter_map(|day| LocalTime::from_exif(&format!("{day} 00:00:00"), None))
                    .collect(),
            })
        })?;
        Ok(names.collect::<Result<_, _>>()?)
    }

    /// Import `id`, to go on with it.
    pub(crate) fn import_to_go_on(&self, id: i64) -> Result<Option<Unfinished>, DbError> {
        Ok(self
            .connection
            .query_row(
                "SELECT id, source_label, destination FROM imports WHERE id = ?1",
                [id],
                |row| {
                    Ok(Unfinished {
                        id: row.get(0)?,
                        label: row.get(1)?,
                        destination: row.get(2)?,
                    })
                },
            )
            .optional()?)
    }

    /// The latest import of this source with files left: a card by its
    /// UUID and label, an iPhone by its UDID, a folder by its path. One
    /// still `running` was cut off by a crash.
    pub(crate) fn unfinished_import(
        &self,
        kind: &str,
        uuid: Option<&str>,
        label: &str,
        path: &str,
    ) -> Result<Option<Unfinished>, DbError> {
        let row = |row: &Row<'_>| {
            Ok(Unfinished {
                id: row.get(0)?,
                label: row.get(1)?,
                destination: row.get(2)?,
            })
        };
        let columns = "SELECT id, source_label, destination FROM imports
             WHERE state IN ('running', 'interrupted') AND source_kind = ?1";
        let found = if kind == "card" {
            self.connection.query_row(
                &format!(
                    "{columns} AND source_uuid IS ?2 AND (source_label = ?3 OR ?4)
                     ORDER BY id DESC LIMIT 1"
                ),
                params![kind, uuid, label, uuid.is_some_and(crate::phone::is_udid)],
                row,
            )
        } else {
            self.connection.query_row(
                &format!("{columns} AND source_path = ?2 ORDER BY id DESC LIMIT 1"),
                params![kind, path],
                row,
            )
        };
        Ok(found.optional()?)
    }

    /// The file on the card is not what the plan says (D40).
    pub(crate) fn mark_source_changed(&self, file: i64) -> Result<(), DbError> {
        self.connection
            .execute("UPDATE files SET source_changed = 1 WHERE id = ?1", [file])?;
        Ok(())
    }

    /// The imports with files noted as changed on their cards (D40), which
    /// are looked at again at the next insertion of the card (D73).
    pub(crate) fn imports_with_changed_files(&self) -> Result<Vec<i64>, DbError> {
        let mut query = self.connection.prepare(
            "SELECT DISTINCT import_id FROM files WHERE source_changed = 1 ORDER BY import_id",
        )?;
        let rows = query.query_map([], |row| row.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The file is on its card as planned after all (D73): it is no more
    /// changed, and one left out as changed goes back to be copied.
    pub(crate) fn restore_changed(&self, file: i64) -> Result<(), DbError> {
        self.change(
            file,
            "UPDATE files SET source_changed = 0,
                state = CASE WHEN state = 'error' AND error = ?2 THEN 'pending' ELSE state END,
                error = CASE WHEN state = 'error' AND error = ?2 THEN NULL ELSE error END
             WHERE id = ?1",
            params![file, crate::import::ISSUE_CHANGED],
        )
    }

    /// A file whose `.part` was cut off goes back to be copied again.
    pub(crate) fn reopen_copied(&self, import: i64) -> Result<(), DbError> {
        self.connection.execute(
            "UPDATE files SET state = 'pending' WHERE import_id = ?1 AND state = 'copied'",
            [import],
        )?;
        Ok(())
    }

    /// A file failed, with the reason for the log.
    pub(crate) fn mark_error(&self, file: i64, message: &str) -> Result<(), DbError> {
        self.change(
            file,
            "UPDATE files SET state = 'error', error = ?2
             WHERE id = ?1 AND state IN ('pending', 'copied')",
            params![file, message],
        )
    }

    /// Runs `sql` as it is (tests).
    #[cfg(test)]
    pub(crate) fn execute_for_test(&self, sql: &str) {
        self.connection.execute_batch(sql).unwrap();
    }

    fn change(&self, file: i64, sql: &str, values: impl rusqlite::Params) -> Result<(), DbError> {
        match self.connection.execute(sql, values)? {
            0 => Err(DbError::WrongState { file }),
            _ => Ok(()),
        }
    }
}

/// The middle of sorted `values`, the mean of the two for an even count.
fn median(values: &[u64]) -> Option<u64> {
    let middle = values.len() / 2;
    match values.len() {
        0 => None,
        n if n % 2 == 1 => Some(values[middle]),
        _ => Some(values[middle - 1] / 2 + values[middle] / 2),
    }
}

/// Where the database of this build is: a development build has its own.
pub(crate) fn default_path() -> PathBuf {
    gtk::glib::user_data_dir()
        .join(crate::config::APP_ID)
        .join("harvest.sqlite3")
}

/// `n` as SQLite keeps it.
fn stored(n: u64) -> Result<i64, DbError> {
    i64::try_from(n).map_err(|_| DbError::TooLarge(n))
}

/// The error of a row whose state, in column `at`, the app does not know.
fn unknown_state(at: usize) -> rusqlite::Error {
    rusqlite::Error::InvalidColumnType(at, "state".to_owned(), rusqlite::types::Type::Text)
}

fn file_record(row: &Row<'_>) -> rusqlite::Result<FileRecord> {
    let state: String = row.get(8)?;
    let state = FileState::parse(&state).ok_or_else(|| unknown_state(8))?;
    Ok(FileRecord {
        id: row.get(0)?,
        position: row.get::<_, i64>(1)?.cast_unsigned(),
        shot: row.get::<_, i64>(2)?.cast_unsigned(),
        source_path: row.get(3)?,
        size: row.get::<_, i64>(4)?.cast_unsigned(),
        mtime_ns: row.get(5)?,
        target_path: row.get(6)?,
        sha1: row.get(7)?,
        state,
        duplicate: row.get(9)?,
        error: row.get(10)?,
        source_changed: row.get(11)?,
        session: row.get(12)?,
    })
}

/// Runs the steps of `steps` the database has not had, each in a
/// transaction with its new `user_version`.
fn migrate(connection: &mut Connection, steps: &[&str]) -> Result<(), DbError> {
    let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    let known = steps.len() as i64;
    if version > known {
        return Err(DbError::TooNew { found: version });
    }
    for (step, sql) in steps.iter().enumerate().skip(version as usize) {
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        transaction.execute_batch(sql)?;
        transaction.pragma_update(None, "user_version", step as i64 + 1)?;
        transaction.commit()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TestDir;

    fn user_version(connection: &Connection) -> i64 {
        connection
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap()
    }

    /// At the first start several threads open the new database at once:
    /// each of them opens it, and its schema is made once.
    #[test]
    fn a_new_database_opened_by_several_threads_at_once_is_made_once() {
        let dir = TestDir::new();
        for round in 0..20 {
            let path = dir.path().join(format!("{round}/harvest.sqlite3"));
            let start = std::sync::Barrier::new(4);
            let opened: Vec<Result<(), String>> = std::thread::scope(|scope| {
                let threads: Vec<_> = (0..4)
                    .map(|_| {
                        scope.spawn(|| {
                            start.wait();
                            Database::open(&path).map(drop).map_err(|e| e.to_string())
                        })
                    })
                    .collect();
                threads.into_iter().map(|t| t.join().unwrap()).collect()
            });
            assert!(
                opened.iter().all(Result::is_ok),
                "round {round}: {opened:?}"
            );
            let connection = Connection::open(&path).unwrap();
            assert_eq!(user_version(&connection), MIGRATIONS.len() as i64);
        }
    }

    fn tables(connection: &Connection) -> Vec<String> {
        let mut query = connection
            .prepare("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")
            .unwrap();
        let names = query.query_map([], |row| row.get(0)).unwrap();
        names.map(Result::unwrap).collect()
    }

    pub(super) fn import() -> NewImport {
        NewImport {
            started_at: 1_790_000_000,
            source_kind: "card",
            source_label: "LUMIX".to_owned(),
            source_uuid: Some("1234-ABCD".to_owned()),
            source_path: "/run/media/u/LUMIX".to_owned(),
            destination: "/home/u/Obrazy".to_owned(),
            pattern: "{date}/{counter}{ext}".to_owned(),
            template: None,
            upload: None,
        }
    }

    pub(super) fn verified<'a>(
        target_path: &'a str,
        sha1: &'a str,
        duplicate: bool,
        warning: Option<&'a str>,
    ) -> Verified<'a> {
        Verified {
            target_path,
            copy: Path::new(target_path),
            mtime_ns: Some(7),
            sha1,
            duplicate,
            warning,
        }
    }

    pub(super) fn file(shot: u64, name: &str) -> NewFile {
        NewFile {
            shot,
            source_path: format!("DCIM/100/{name}"),
            size: 1000,
            mtime_ns: 1_790_000_000_000_000_001,
            taken: Some("2026-10-25 09:05:12".to_owned()),
            shift: 0,
            camera: Some("DC-S5M2".to_owned()),
            key: Some(format!("photo 1000 2026-10-25 09:05:12 DC-S5M2 {name}")),
            target_path: format!("2026/{name}"),
            session: None,
        }
    }

    #[test]
    fn an_empty_database_gets_the_whole_schema() {
        let dir = TestDir::new();
        let database = Database::open(&dir.path().join("a/b/harvest.sqlite3")).unwrap();
        let connection = &database.connection;
        assert_eq!(user_version(connection), MIGRATIONS.len() as i64);
        assert_eq!(
            tables(connection),
            [
                "counter",
                "files",
                "imports",
                "on_disk",
                "renamed",
                "renamed_folders",
                "renames",
                "uploads"
            ]
        );
        assert_eq!(database.next_number().unwrap(), 1);
        let mode: String = connection
            .pragma_query_value(None, "journal_mode", |row| row.get(0))
            .unwrap();
        assert_eq!(mode, "wal");
        let synchronous: i64 = connection
            .pragma_query_value(None, "synchronous", |row| row.get(0))
            .unwrap();
        assert_eq!(synchronous, 2, "FULL");
    }

    #[test]
    fn a_database_of_version_1_keeps_its_imports() {
        let dir = TestDir::new();
        let path = dir.path().join("harvest.sqlite3");
        {
            let mut connection = Connection::open(&path).unwrap();
            migrate(&mut connection, &MIGRATIONS[..1]).unwrap();
            assert_eq!(user_version(&connection), 1);
            assert_eq!(tables(&connection), ["files", "imports"]);
            connection
                .execute(
                    "INSERT INTO imports (id, started_at, source_kind, source_label,
                        source_path, destination, pattern, state)
                     VALUES (7, 1, 'folder', 'a', '/a', '/b', '{name}{ext}', 'finished')",
                    [],
                )
                .unwrap();
        }
        let database = Database::open(&path).unwrap();
        assert_eq!(user_version(&database.connection), MIGRATIONS.len() as i64);
        assert_eq!(
            database.import_state(7).unwrap(),
            Some(ImportState::Finished)
        );
        assert_eq!(database.next_number().unwrap(), 1);
        // Opened again, nothing runs twice.
        drop(database);
        let database = Database::open(&path).unwrap();
        assert_eq!(database.next_number().unwrap(), 1);
    }

    /// The table of the photos on disk, a line a row, by path.
    fn photos_on_disk(connection: &Connection) -> Vec<String> {
        let mut query = connection
            .prepare("SELECT path, size, mtime_ns, key, sha1 FROM on_disk ORDER BY path")
            .unwrap();
        let rows = query
            .query_map([], |row| {
                Ok(format!(
                    "{} {} {:?} {:?} {:?}",
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, Option<i64>>(2)?,
                    row.get::<_, Option<String>>(3)?,
                    row.get::<_, Option<String>>(4)?
                ))
            })
            .unwrap();
        rows.map(Result::unwrap).collect()
    }

    #[test]
    fn a_database_of_version_5_moves_its_copies_to_the_photos_on_disk() {
        let dir = TestDir::new();
        let path = dir.path().join("harvest.sqlite3");
        {
            let mut connection = Connection::open(&path).unwrap();
            migrate(&mut connection, &MIGRATIONS[..5]).unwrap();
            connection
                .execute_batch(
                    "INSERT INTO imports (id, started_at, source_kind, source_label,
                        source_path, destination, pattern, state)
                     VALUES (1, 1, 'card', 'LUMIX', '/m/LUMIX', '/home/u/Obrazy/', 'p', 'finished'),
                        (2, 2, 'card', 'LUMIX', '/m/LUMIX', '/home/u/Obrazy', 'p', 'finished');
                     INSERT INTO files (import_id, position, shot, source_path, size, mtime_ns,
                        taken, camera, target_path, sha1, state, duplicate)
                     VALUES (1, 0, 0, 'a.JPG', 10, 5, '2026-10-25 09:05:12', 'DC-S5M2',
                            '2026/a.JPG', 'aa', 'verified', 0),
                        (1, 1, 1, 'b.JPG', 20, 5, NULL, NULL, '2026/b.JPG', 'bb',
                            'deleted_from_card', 0),
                        (1, 2, 2, 'c.JPG', 30, 5, NULL, NULL, '2026/c.JPG', NULL, 'error', 0),
                        (1, 3, 3, 'd.JPG', 40, 5, NULL, NULL, '2026/d.JPG', 'dd', 'copied', 0),
                        (2, 0, 0, 'a.JPG', 11, 5, NULL, NULL, '2026/a.JPG', 'a2', 'verified', 1),
                        (2, 1, 1, 'e.MP4', 50, 5, NULL, NULL, '2026/e.MP4', 'ee', 'uploaded', 0);",
                )
                .unwrap();
        }
        let database = Database::open(&path).unwrap();
        // The latest import of a path wins; the header of each is still to
        // be read.
        assert_eq!(
            photos_on_disk(&database.connection),
            [
                "/home/u/Obrazy/2026/a.JPG 11 None None Some(\"a2\")",
                "/home/u/Obrazy/2026/b.JPG 20 None None Some(\"bb\")",
                "/home/u/Obrazy/2026/e.MP4 50 None None Some(\"ee\")",
            ]
        );
        let mut query = database
            .connection
            .prepare(
                "SELECT name FROM sqlite_master WHERE type = 'index'
                 AND name NOT LIKE 'sqlite_%' ORDER BY name",
            )
            .unwrap();
        let indexes: Vec<String> = query
            .query_map([], |row| row.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert_eq!(
            indexes,
            [
                "files_by_sha1",
                "files_of_import",
                "files_of_shot",
                "on_disk_by_key",
                "renamed_by_old_path",
                "uploads_of_server"
            ]
        );
    }

    /// What was known by the speed noted or missing goes to the column of
    /// its own; an import not over had no break yet.
    #[test]
    fn a_database_of_version_6_knows_the_imports_with_a_break() {
        let dir = TestDir::new();
        let path = dir.path().join("harvest.sqlite3");
        {
            let mut connection = Connection::open(&path).unwrap();
            migrate(&mut connection, &MIGRATIONS[..6]).unwrap();
            connection
                .execute_batch(
                    "INSERT INTO imports (id, started_at, finished_at, source_kind, source_label,
                        source_path, destination, pattern, state, read_bytes, read_ms)
                     VALUES (1, 100, 160, 'card', 'A', '/a', '/b', 'p', 'finished', 9, 50000),
                        (2, 200, 9000, 'card', 'A', '/a', '/b', 'p', 'finished', NULL, NULL),
                        (3, 300, NULL, 'card', 'A', '/a', '/b', 'p', 'interrupted', NULL, NULL);",
                )
                .unwrap();
        }
        let database = Database::open(&path).unwrap();
        let resumed: Vec<bool> = (1..=3).map(|id| database.is_resumed(id).unwrap()).collect();
        assert_eq!(resumed, [false, true, false]);
        let took: Vec<_> = database.imports().unwrap().iter().map(|i| i.took).collect();
        assert_eq!(took, [None, None, Some(60)]);
    }

    #[test]
    fn an_import_tells_the_clocks_that_were_corrected() {
        let dir = TestDir::new();
        let mut database = Database::open(&dir.path().join("harvest.sqlite3")).unwrap();
        let of = |name: &str, camera: Option<&str>, shift| NewFile {
            camera: camera.map(ToOwned::to_owned),
            shift,
            ..file(0, name)
        };
        let id = database
            .plan_import(&import(), 0, |_| {
                vec![
                    of("1.JPG", Some("iPhone 15"), -60),
                    of("2.JPG", Some("DC-S5M2"), 90),
                    of("3.JPG", Some("DC-S5M2"), 90),
                    of("4.JPG", Some("X100V"), 0),
                    // A video that names no camera.
                    of("5.MP4", None, 90),
                ]
            })
            .unwrap();
        assert_eq!(
            database.corrected_clocks(id).unwrap(),
            [("DC-S5M2".to_owned(), 90), ("iPhone 15".to_owned(), -60)]
        );
        assert_eq!(database.corrected_clocks(id + 1).unwrap(), []);
        let mut cameras = database.cameras().unwrap();
        cameras.sort();
        assert_eq!(cameras, ["DC-S5M2", "X100V", "iPhone 15"]);
    }

    /// Nothing imported before the clocks could be corrected was (D79).
    #[test]
    fn a_database_of_version_15_has_no_corrected_clock() {
        let dir = TestDir::new();
        let path = dir.path().join("harvest.sqlite3");
        {
            let mut connection = Connection::open(&path).unwrap();
            migrate(&mut connection, &MIGRATIONS[..15]).unwrap();
            connection
                .execute_batch(
                    "INSERT INTO imports (id, started_at, source_kind, source_label,
                        source_path, destination, pattern, state)
                     VALUES (1, 1, 'card', 'LUMIX', '/m/LUMIX', '/home/u/Obrazy', 'p', 'finished');
                     INSERT INTO files (import_id, position, shot, source_path, size, mtime_ns,
                        taken, camera, target_path, sha1, state)
                     VALUES (1, 0, 0, 'a.JPG', 10, 5, '2026-10-25 09:05:12', 'DC-S5M2',
                            '2026/a.JPG', 'aa', 'verified'),
                        (1, 1, 1, 'b.JPG', 20, 5, NULL, NULL, '2026/b.JPG', 'bb', 'verified');",
                )
                .unwrap();
        }
        let database = Database::open(&path).unwrap();
        assert_eq!(user_version(&database.connection), MIGRATIONS.len() as i64);
        assert_eq!(
            database.times_of(1).unwrap(),
            [(Some("2026-10-25 09:05:12".to_owned()), 0), (None, 0)]
        );
    }

    #[test]
    fn a_migration_that_fails_leaves_the_version_before_it() {
        let dir = TestDir::new();
        let mut connection = Connection::open(dir.path().join("harvest.sqlite3")).unwrap();
        let steps = [
            MIGRATIONS[0],
            "CREATE TABLE half (a); CREATE TABLE imports (a);",
        ];
        assert!(migrate(&mut connection, &steps).is_err());
        assert_eq!(user_version(&connection), 1);
        assert!(!tables(&connection).contains(&"half".to_owned()));
    }

    #[test]
    fn a_database_of_a_newer_program_is_left_alone() {
        let dir = TestDir::new();
        let path = dir.path().join("harvest.sqlite3");
        {
            let connection = Connection::open(&path).unwrap();
            connection.pragma_update(None, "user_version", 99).unwrap();
        }
        assert!(matches!(
            Database::open(&path),
            Err(DbError::TooNew { found: 99 })
        ));
        let connection = Connection::open(&path).unwrap();
        assert_eq!(user_version(&connection), 99);
        assert!(tables(&connection).is_empty());
    }

    #[test]
    fn the_counter_goes_on_from_one_import_to_the_next() {
        let dir = TestDir::new();
        let path = dir.path().join("harvest.sqlite3");
        let mut database = Database::open(&path).unwrap();
        let mut given = 0;
        database
            .plan_import(&import(), 3, |first| {
                given = first;
                vec![file(0, "a.JPG")]
            })
            .unwrap();
        assert_eq!(given, 1);
        database
            .plan_import(&import(), 2, |first| {
                given = first;
                vec![file(0, "b.JPG")]
            })
            .unwrap();
        assert_eq!(given, 4);
        drop(database);
        // Across a restart, and with an import that takes no numbers.
        let mut database = Database::open(&path).unwrap();
        assert_eq!(database.next_number().unwrap(), 6);
        database
            .plan_import(&import(), 0, |_| vec![file(0, "c.JPG")])
            .unwrap();
        assert_eq!(database.next_number().unwrap(), 6);
    }

    /// Set lower, the counter still knows which numbers were given; the
    /// database of version 7 takes all before the next one for given.
    #[test]
    fn the_counter_can_be_set_lower_and_knows_the_numbers_given() {
        let dir = TestDir::new();
        let path = dir.path().join("harvest.sqlite3");
        {
            let mut connection = Connection::open(&path).unwrap();
            migrate(&mut connection, &MIGRATIONS[..7]).unwrap();
            connection
                .execute("UPDATE counter SET next = 500", [])
                .unwrap();
        }
        let mut database = Database::open(&path).unwrap();
        assert_eq!(database.given_numbers().unwrap(), 500);
        database.set_next_number(412).unwrap();
        let mut given = 0;
        database
            .plan_import(&import(), 3, |first| {
                given = first;
                vec![file(0, "a.JPG")]
            })
            .unwrap();
        assert_eq!((given, database.next_number().unwrap()), (412, 415));
        assert_eq!(database.given_numbers().unwrap(), 500);
        database.set_next_number(600).unwrap();
        assert_eq!(database.given_numbers().unwrap(), 500);
        database
            .plan_import(&import(), 1, |_| vec![file(0, "b.JPG")])
            .unwrap();
        assert_eq!(database.given_numbers().unwrap(), 601);
    }

    #[test]
    fn a_plan_that_fails_reserves_no_numbers() {
        let dir = TestDir::new();
        let mut database = Database::open(&dir.path().join("harvest.sqlite3")).unwrap();
        let result = database.plan_import(&import(), 5, |_| {
            let mut bad = file(0, "b.JPG");
            // More than SQLite can hold.
            bad.size = u64::MAX;
            vec![file(0, "a.JPG"), bad]
        });
        assert!(result.is_err());
        assert_eq!(database.next_number().unwrap(), 1);
        let imports: i64 = database
            .connection
            .query_row("SELECT count(*) FROM imports", [], |row| row.get(0))
            .unwrap();
        let files: i64 = database
            .connection
            .query_row("SELECT count(*) FROM files", [], |row| row.get(0))
            .unwrap();
        assert_eq!((imports, files), (0, 0));
    }

    #[test]
    fn two_writers_never_get_the_same_numbers() {
        let dir = TestDir::new();
        let path = dir.path().join("harvest.sqlite3");
        Database::open(&path).unwrap();
        let threads: Vec<_> = (0..2)
            .map(|_| {
                let path = path.clone();
                std::thread::spawn(move || {
                    let mut database = Database::open(&path).unwrap();
                    let mut firsts = Vec::new();
                    for _ in 0..20 {
                        database
                            .plan_import(&import(), 2, |first| {
                                firsts.push(first);
                                vec![file(0, "a.JPG")]
                            })
                            .unwrap();
                    }
                    firsts
                })
            })
            .collect();
        let mut all: Vec<u64> = threads
            .into_iter()
            .flat_map(|t| t.join().unwrap())
            .collect();
        all.sort_unstable();
        assert_eq!(all, (0..40).map(|n| 1 + n * 2).collect::<Vec<u64>>());
    }

    /// A finished import of `gb` GB at `speed` MB/s.
    fn finished(database: &mut Database, uuid: &str, gb: u64, speed: u64) -> i64 {
        let mut new = import();
        new.source_uuid = Some(uuid.to_owned());
        let id = database
            .plan_import(&new, 0, |_| vec![file(0, "a.JPG")])
            .unwrap();
        database
            .set_import_state(id, ImportState::Finished, 2)
            .unwrap();
        let bytes = gb * 1_000_000_000;
        database
            .set_speed(id, bytes, (bytes / (speed * 1000)).max(1))
            .unwrap();
        id
    }

    #[test]
    fn the_speed_is_the_median_of_the_latest_imports_of_the_card() {
        let dir = TestDir::new();
        let mut database = Database::open(&dir.path().join("harvest.sqlite3")).unwrap();
        assert_eq!(database.recent_speed(Some("A")).unwrap(), None);
        // An old one, out of the latest five of its card.
        finished(&mut database, "A", 2, 500);
        for speed in [40, 100, 50, 25, 200] {
            finished(&mut database, "A", 2, speed);
        }
        assert_eq!(database.recent_speed(Some("A")).unwrap(), Some(50_000_000));
        // Too small to count.
        finished(&mut database, "B", 0, 1);
        // A card without imports of its own takes those of any card.
        assert_eq!(database.recent_speed(Some("C")).unwrap(), Some(50_000_000));
        assert_eq!(database.recent_speed(None).unwrap(), Some(50_000_000));
        finished(&mut database, "C", 6, 100);
        finished(&mut database, "C", 6, 120);
        assert_eq!(database.recent_speed(Some("C")).unwrap(), Some(110_000_000));
    }

    #[test]
    fn an_import_counts_for_the_speed_from_a_gigabyte() {
        let dir = TestDir::new();
        let mut database = Database::open(&dir.path().join("harvest.sqlite3")).unwrap();
        let finished = |database: &mut Database, bytes: u64| {
            let id = database
                .plan_import(&import(), 0, |_| vec![file(0, "a.JPG")])
                .unwrap();
            database
                .set_import_state(id, ImportState::Finished, 2)
                .unwrap();
            // 100 MB/s.
            database.set_speed(id, bytes, bytes / 100_000).unwrap();
        };
        finished(&mut database, 999_999_000);
        assert_eq!(database.recent_speed(None).unwrap(), None);
        finished(&mut database, 1_000_000_000);
        assert_eq!(database.recent_speed(None).unwrap(), Some(100_000_000));
    }

    #[test]
    fn an_import_with_a_break_does_not_count_for_the_speed() {
        let dir = TestDir::new();
        let mut database = Database::open(&dir.path().join("harvest.sqlite3")).unwrap();
        // No time noted, as for an import that was interrupted.
        let id = database
            .plan_import(&import(), 0, |_| vec![file(0, "a.JPG")])
            .unwrap();
        database
            .set_import_state(id, ImportState::Finished, 2)
            .unwrap();
        assert_eq!(database.recent_speed(None).unwrap(), None);
        // Tried again, with the time of its first run noted.
        let id = finished(&mut database, "A", 2, 100);
        assert_eq!(database.recent_speed(None).unwrap(), Some(100_000_000));
        database.mark_resumed(id).unwrap();
        database
            .set_import_state(id, ImportState::Finished, 3)
            .unwrap();
        assert_eq!(database.recent_speed(None).unwrap(), None);
    }

    /// The Log lists the imports, the latest first, with the files
    /// copied and those not, and the first copied for its thumbnail (D50).
    #[test]
    fn the_imports_are_listed_the_latest_first_with_their_numbers() {
        let dir = TestDir::new();
        let mut database = Database::open(&dir.path().join("harvest.sqlite3")).unwrap();
        let first = database
            .plan_import(&import(), 0, |_| {
                vec![
                    file(0, "a.JPG"),
                    file(1, "b.JPG"),
                    file(2, "c.JPG"),
                    file(3, "d.JPG"),
                ]
            })
            .unwrap();
        let files = database.files(first).unwrap();
        database.mark_error(files[0].id, "source: EIO").unwrap();
        database
            .mark_verified(files[1].id, &verified("2026/b.JPG", "bb", false, None))
            .unwrap();
        database
            .mark_verified(files[2].id, &verified("2026/c.JPG", "cc", true, None))
            .unwrap();
        database.mark_error(files[3].id, "abandoned").unwrap();
        database
            .set_import_state(first, ImportState::Finished, 1_790_000_100)
            .unwrap();
        let later = NewImport {
            started_at: 1_790_000_500,
            source_kind: "folder",
            source_label: "zdjęcia".to_owned(),
            ..import()
        };
        let second = database
            .plan_import(&later, 0, |_| vec![file(0, "e.JPG")])
            .unwrap();

        let listed = database.imports().unwrap();
        let numbers: Vec<_> = listed
            .iter()
            .map(|i| (i.id, i.card, i.state, i.files, i.copied, i.failed, i.size))
            .collect();
        assert_eq!(
            numbers,
            [
                (second, false, ImportState::Running, 1, 0, 0, 0),
                (first, true, ImportState::Finished, 4, 2, 2, 2000),
            ]
        );
        assert_eq!(listed[1].source_uuid.as_deref(), Some("1234-ABCD"));
        assert_eq!(listed[1].to_try_again, 1);
        assert_eq!(listed[1].took, Some(100));
        assert!(!database.is_resumed(first).unwrap());
        assert_eq!(
            listed[1].photo.as_ref().map(|p| p.target_path.as_str()),
            Some("2026/b.JPG")
        );
        assert!(listed[0].photo.is_none());
        // One alone is the same as in the list.
        for import in &listed {
            let alone = database.import_listing(import.id).unwrap();
            assert_eq!(alone.as_ref(), Some(import));
        }
        assert_eq!(database.import_listing(second + 1).unwrap(), None);
    }

    /// The schema still lets `failed` in, a state no version wrote.
    #[test]
    fn an_import_in_a_state_not_known_is_an_error() {
        let dir = TestDir::new();
        let mut database = Database::open(&dir.path().join("harvest.sqlite3")).unwrap();
        let id = database
            .plan_import(&import(), 0, |_| vec![file(0, "a.JPG")])
            .unwrap();
        database
            .connection
            .execute("UPDATE imports SET state = 'failed' WHERE id = ?1", [id])
            .unwrap();
        assert!(database.imports().is_err());
    }

    #[test]
    fn a_file_goes_through_its_states_in_order() {
        let dir = TestDir::new();
        let mut database = Database::open(&dir.path().join("harvest.sqlite3")).unwrap();
        let id = database
            .plan_import(&import(), 0, |_| {
                vec![file(0, "a.JPG"), file(0, "a.RW2"), file(1, "b.JPG")]
            })
            .unwrap();
        let files = database.files(id).unwrap();
        assert_eq!(files.len(), 3);
        assert!(files.iter().all(|f| f.state == FileState::Pending));
        assert_eq!(files[1].shot, 0);
        assert_eq!(files[1].mtime_ns, 1_790_000_000_000_000_001);

        database.mark_copied(files[0].id, "aa").unwrap();
        // Not copied twice.
        assert!(matches!(
            database.mark_copied(files[0].id, "bb"),
            Err(DbError::WrongState { .. })
        ));
        database
            .mark_verified(files[0].id, &verified("2026/a-1.JPG", "aa", false, None))
            .unwrap();
        database
            .mark_verified(
                files[1].id,
                &verified("2026/a-1.RW2", "cc", true, Some("time")),
            )
            .unwrap();
        database.mark_error(files[2].id, "EIO").unwrap();
        // A verified file does not turn into an error.
        assert!(database.mark_error(files[0].id, "late").is_err());

        let files = database.files(id).unwrap();
        assert_eq!(files[0].state, FileState::Verified);
        assert_eq!(files[0].target_path, "2026/a-1.JPG");
        assert_eq!(files[0].sha1.as_deref(), Some("aa"));
        assert!(!files[0].duplicate);
        assert!(files[1].duplicate);
        assert_eq!(files[1].error.as_deref(), Some("time"));
        assert_eq!(files[2].state, FileState::Error);
        assert_eq!(files[2].error.as_deref(), Some("EIO"));

        database
            .set_import_state(id, ImportState::Interrupted, 5)
            .unwrap();
        assert_eq!(
            database.import_state(id).unwrap(),
            Some(ImportState::Interrupted)
        );
        assert_eq!(database.import_state(id + 1).unwrap(), None);
    }

    /// A file imported before is in a new import of the card only as
    /// planned: what an earlier import read of it, its state, its sum,
    /// counts for nothing, and the deletion gate waits for the sums of
    /// this import (PLAN.md 4.8, D37).
    #[test]
    fn a_file_imported_before_is_only_planned_in_a_new_import() {
        let dir = TestDir::new();
        let mut database = Database::open(&dir.path().join("harvest.sqlite3")).unwrap();
        let first = database
            .plan_import(&import(), 0, |_| vec![file(0, "a.JPG")])
            .unwrap();
        let earlier = database.files(first).unwrap();
        database
            .mark_verified(earlier[0].id, &verified("2026/a.JPG", "aa", false, None))
            .unwrap();

        let again = database
            .plan_import(&import(), 0, |_| vec![file(0, "a.JPG")])
            .unwrap();
        let files = database.files(again).unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].state, FileState::Pending);
        assert_eq!(files[0].sha1, None);
        assert!(!files[0].duplicate);
        assert_eq!(database.files(first).unwrap()[0].state, FileState::Verified);
    }

    #[test]
    fn a_file_name_is_the_end_of_its_path() {
        assert_eq!(file_name("DCIM/100/P1.JPG"), "P1.JPG");
        assert_eq!(file_name("P1.JPG"), "P1.JPG");
    }

    #[test]
    fn the_latest_session_names_come_first_once_each() {
        let dir = TestDir::new();
        let mut database = Database::open(&dir.path().join("harvest.sqlite3")).unwrap();
        assert!(database.recent_sessions(5).unwrap().is_empty());
        let named = |name: &str| NewFile {
            session: Some(name.to_owned()),
            ..file(0, "a.JPG")
        };
        for session in ["Hel", "Gdynia", "Hel", ""] {
            database
                .plan_import(&import(), 0, |_| vec![named(session), file(1, "b.JPG")])
                .unwrap();
        }
        let names = |limit| {
            let used = database.recent_sessions(limit).unwrap();
            used.into_iter().map(|u| u.name).collect::<Vec<_>>()
        };
        assert_eq!(names(5), ["Hel", "Gdynia"]);
        assert_eq!(names(1), ["Hel"]);
    }

    /// The days of the photos of the session, by the corrected clock, and
    /// only those of the latest import with the name.
    #[test]
    fn a_session_name_comes_with_the_days_of_its_session() {
        let dir = TestDir::new();
        let mut database = Database::open(&dir.path().join("harvest.sqlite3")).unwrap();
        let taken = |name: &str, taken: Option<&str>, shift| NewFile {
            session: Some(name.to_owned()),
            taken: taken.map(str::to_owned),
            shift,
            ..file(0, "a.JPG")
        };
        let hour = 3_600;
        for files in [
            vec![taken("Hel", Some("2026-05-01 10:00:00"), 0)],
            vec![
                taken("Hel", Some("2026-12-13 22:00:00.25"), 0),
                taken("Hel", Some("2026-12-13 23:30:00"), hour),
                taken("Hel", None, 0),
                taken("Gdynia", Some("2027-01-01 00:10:00"), -hour),
                taken("Sopot", None, 0),
            ],
        ] {
            let numbered = |(i, f): (usize, NewFile)| NewFile {
                source_path: format!("DCIM/100/{i}.JPG"),
                target_path: format!("2026/{i}.JPG"),
                ..f
            };
            let files: Vec<_> = files.into_iter().enumerate().map(numbered).collect();
            database.plan_import(&import(), 0, |_| files).unwrap();
        }
        let days = |used: &NameUsed| {
            let mut days: Vec<_> = used.days.iter().map(LocalTime::iso).collect();
            days.sort();
            (used.name.clone(), days.join(" "))
        };
        let used: Vec<_> = (database.recent_sessions(5).unwrap().iter())
            .map(days)
            .collect();
        let expected = [
            ("Sopot", ""),
            ("Gdynia", "2026-12-31 00:00:00"),
            ("Hel", "2026-12-13 00:00:00 2026-12-14 00:00:00"),
        ]
        .map(|(name, days)| (name.to_owned(), days.to_owned()));
        assert_eq!(used, expected);
    }

    #[test]
    fn an_unfinished_import_is_found_by_its_card_or_folder() {
        let dir = TestDir::new();
        let mut database = Database::open(&dir.path().join("harvest.sqlite3")).unwrap();
        let find = |database: &Database, uuid, label| {
            database
                .unfinished_import("card", uuid, label, "/none")
                .unwrap()
                .map(|u| u.id)
        };
        let id = database
            .plan_import(&import(), 0, |_| vec![file(0, "a.JPG")])
            .unwrap();
        // Cut off by a crash, it is still `running`.
        assert_eq!(find(&database, Some("1234-ABCD"), "LUMIX"), Some(id));
        assert_eq!(find(&database, Some("FFFF-0000"), "LUMIX"), None);
        assert_eq!(find(&database, Some("1234-ABCD"), "OTHER"), None);
        database
            .set_import_state(id, ImportState::Interrupted, 3)
            .unwrap();
        assert_eq!(find(&database, Some("1234-ABCD"), "LUMIX"), Some(id));
        database
            .set_import_state(id, ImportState::Finished, 4)
            .unwrap();
        assert_eq!(find(&database, Some("1234-ABCD"), "LUMIX"), None);

        // An iPhone may have another name since.
        let udid = "00008110-0011AA22BB33C44D";
        let mut phone = import();
        phone.source_uuid = Some(udid.to_owned());
        let id = database
            .plan_import(&phone, 0, |_| vec![file(0, "a.JPG")])
            .unwrap();
        assert_eq!(find(&database, Some(udid), "iPhone (Ala)"), Some(id));

        let mut folder = import();
        folder.source_kind = "folder";
        folder.source_uuid = None;
        folder.source_path = "/photos".to_owned();
        let id = database
            .plan_import(&folder, 0, |_| vec![file(0, "a.JPG")])
            .unwrap();
        let by_path = |path| {
            database
                .unfinished_import("folder", None, "whatever", path)
                .unwrap()
                .map(|u| u.id)
        };
        assert_eq!(by_path("/photos"), Some(id));
        assert_eq!(by_path("/other"), None);
    }

    #[test]
    fn the_schema_refuses_a_state_it_does_not_know() {
        let dir = TestDir::new();
        let mut database = Database::open(&dir.path().join("harvest.sqlite3")).unwrap();
        let id = database
            .plan_import(&import(), 0, |_| vec![file(0, "a.JPG")])
            .unwrap();
        let wrong = database.connection.execute(
            "UPDATE files SET state = 'almost' WHERE import_id = ?1",
            [id],
        );
        assert!(wrong.is_err());
    }

    #[test]
    fn a_photo_gone_from_the_disk_goes_only_with_the_time_it_had() {
        let dir = TestDir::new();
        let mut database = Database::open(&dir.path().join("harvest.sqlite3")).unwrap();
        let file = |path: &str| DiskFile {
            path: path.to_owned(),
            size: 10,
            mtime_ns: Some(100),
            key: None,
            sha1: None,
        };
        database
            .put_on_disk(&[file("/p/a.JPG"), file("/p/b.JPG")])
            .unwrap();
        // b.JPG was written again since it was found gone: it stays.
        let gone = [
            ("/p/a.JPG".to_owned(), Some(100)),
            ("/p/b.JPG".to_owned(), Some(200)),
        ];
        assert_eq!(database.remove_from_disk(&gone).unwrap(), 1);
        let left: Vec<String> = (database.photos_on_disk().unwrap().into_iter())
            .map(|f| f.path)
            .collect();
        assert_eq!(left, ["/p/b.JPG"]);
    }
}
