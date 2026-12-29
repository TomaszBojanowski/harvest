// SPDX-License-Identifier: GPL-3.0-or-later

//! The queue of the files to upload to an Immich server (D52): a verified
//! file of an import that is to be uploaded waits from the transaction that
//! verified it on.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension, ToSql, params};

use super::{Database, DbError};
use crate::scan::{Kind, kind_of};

/// Where the files of an import are uploaded to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct UploadTo {
    /// The address of the Immich server.
    pub(crate) server: String,
    /// The name of the album, with its tokens.
    pub(crate) album: Option<String>,
    /// The RAW+JPG pairs become stacks there (D109).
    pub(crate) stacks: bool,
}

/// A RAW+JPG pair on the server that is to be a stack.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Pair {
    /// The photo, which goes on top, and its RAW file.
    pub(crate) files: [i64; 2],
    /// Their names on the server.
    pub(crate) assets: [String; 2],
}

/// A file on the server that is not in its album yet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ForAlbum {
    pub(crate) file: i64,
    /// Its name on the server.
    pub(crate) asset: String,
    /// The name of the album, with its tokens.
    pub(crate) album: String,
    /// As the camera wrote it, and the seconds its clock is corrected by
    /// (D79).
    pub(crate) taken: Option<String>,
    pub(crate) shift: i64,
    pub(crate) mtime_ns: i64,
    pub(crate) session: Option<String>,
}

/// A file that waits for its upload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Upload {
    pub(crate) file: i64,
    pub(crate) import: i64,
    /// The folder of its import.
    pub(crate) destination: PathBuf,
    /// The copy on disk.
    pub(crate) copy: PathBuf,
    pub(crate) size: u64,
    /// The sum the import verified.
    pub(crate) sha1: String,
    /// The times in a row it could not go, and the last of them.
    pub(crate) tries: usize,
    pub(crate) tried_at: Option<i64>,
}

/// What the server has of a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Uploaded<'a> {
    /// Its name on the server.
    pub(crate) asset: &'a str,
    /// The server had it before.
    pub(crate) already: bool,
    /// It is in the trash there, so it does not count as uploaded (D54).
    pub(crate) trashed: bool,
}

/// A file that was not uploaded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FailedUpload {
    /// Relative to the destination.
    pub(crate) target_path: String,
    pub(crate) error: String,
}

/// How far the uploads of an import got.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ImportUploads {
    /// The server they go to.
    pub(crate) server: Option<String>,
    /// The folder of the import, where the copies are.
    pub(crate) destination: String,
    /// The files that are uploaded or to be.
    pub(crate) total: u64,
    /// The files the server has: those it had before and those of them in
    /// its trash too.
    pub(crate) done: u64,
    pub(crate) already: u64,
    pub(crate) trashed: u64,
    pub(crate) waiting: u64,
    /// The waiting files that could not go so far.
    pub(crate) tried: u64,
    /// The files the server has that are not in their album.
    pub(crate) to_album: u64,
    /// The name of the album they go to, with its tokens, if any.
    pub(crate) album: Option<String>,
    /// The files that go into an album and are of a session without a name.
    pub(crate) no_session: u64,
    /// The RAW+JPG pairs the server has that are not stacked yet.
    pub(crate) to_stack: u64,
    /// The files with a verified copy that are not to be uploaded.
    pub(crate) others: u64,
    pub(crate) bytes: u64,
    pub(crate) bytes_done: u64,
    pub(crate) failed: Vec<FailedUpload>,
}

/// Whether another file of its shot was imported with the file `f`: alone
/// it is in no stack.
const HAS_ANOTHER: &str = "EXISTS (SELECT 1 FROM files o
    WHERE o.import_id = f.import_id AND o.shot = f.shot AND o.id <> f.id)";

/// A file just verified waits for the server its import is to go to, if
/// any; in the transaction of its verification.
pub(super) fn wait(connection: &Connection, file: i64) -> Result<(), rusqlite::Error> {
    connection.execute(
        &format!(
            "INSERT INTO uploads (file_id, server, state, to_stack)
             SELECT f.id, i.upload_server, 'waiting', i.upload_stacks AND {HAS_ANOTHER}
             FROM files f JOIN imports i ON i.id = f.import_id
             WHERE f.id = ?1 AND i.upload_server IS NOT NULL
             ON CONFLICT (file_id) DO NOTHING"
        ),
        [file],
    )?;
    Ok(())
}

impl Database {
    /// The files that wait for `server`, those that could not go the least
    /// often first, then in the order they were planned in.
    pub(crate) fn waiting_uploads(&self, server: &str) -> Result<Vec<Upload>, DbError> {
        let mut query = self.connection.prepare(
            "SELECT f.id, i.destination, f.target_path, f.size, f.sha1, u.tries, u.tried_at,
                f.import_id
             FROM uploads u JOIN files f ON f.id = u.file_id
                JOIN imports i ON i.id = f.import_id
             WHERE u.server = ?1 AND u.state = 'waiting'
             ORDER BY u.tries, f.id",
        )?;
        let rows = query.query_map([server], |row| {
            let destination = PathBuf::from(row.get::<_, String>(1)?);
            let target: String = row.get(2)?;
            Ok(Upload {
                file: row.get(0)?,
                import: row.get(7)?,
                copy: destination.join(target),
                destination,
                size: row.get::<_, i64>(3)?.cast_unsigned(),
                sha1: row.get(4)?,
                tries: usize::try_from(row.get::<_, i64>(5)?).unwrap_or(0),
                tried_at: row.get(6)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The file could not go to `server` at `now`, and waits on. As with
    /// [`Self::upload_done`] and [`Self::upload_failed`], one that waits for
    /// another server by now stays as it is.
    pub(crate) fn upload_tried(&self, server: &str, file: i64, now: i64) -> Result<(), DbError> {
        self.connection.execute(
            "UPDATE uploads SET tries = tries + 1, tried_at = ?3
             WHERE file_id = ?1 AND server = ?2 AND state = 'waiting'",
            params![file, server, now],
        )?;
        Ok(())
    }

    /// The files that wait for `server` are tried again as if they never
    /// had been.
    pub(crate) fn forget_upload_tries(&self, server: &str) -> Result<(), DbError> {
        self.connection.execute(
            "UPDATE uploads SET tries = 0, tried_at = NULL
             WHERE server = ?1 AND state = 'waiting'",
            [server],
        )?;
        Ok(())
    }

    /// `server` has the file. Unless it is in the trash there, its state
    /// says so too.
    pub(crate) fn upload_done(
        &self,
        server: &str,
        file: i64,
        uploaded: &Uploaded<'_>,
    ) -> Result<(), DbError> {
        let transaction = self.connection.unchecked_transaction()?;
        let changed = transaction.execute(
            "UPDATE uploads SET state = 'done', asset_id = ?3, already = ?4, trashed = ?5,
                error = NULL
             WHERE file_id = ?1 AND server = ?2 AND state = 'waiting'",
            params![
                file,
                server,
                uploaded.asset,
                uploaded.already,
                uploaded.trashed
            ],
        )?;
        if changed > 0 && !uploaded.trashed {
            transaction.execute(
                "UPDATE files SET state = 'uploaded' WHERE id = ?1 AND state = 'verified'",
                [file],
            )?;
        }
        transaction.commit()?;
        Ok(())
    }

    /// The file cannot be uploaded to `server`, for this reason.
    pub(crate) fn upload_failed(
        &self,
        server: &str,
        file: i64,
        error: &str,
    ) -> Result<(), DbError> {
        self.connection.execute(
            "UPDATE uploads SET state = 'failed', error = ?3
             WHERE file_id = ?1 AND server = ?2 AND state = 'waiting'",
            params![file, server, error],
        )?;
        Ok(())
    }

    /// A file uploaded to `server` is not there any more, for this reason:
    /// it counts as one that could not go, and waits for nothing until it is
    /// uploaded again (D87).
    pub(crate) fn lost_on_server(&self, server: &str, file: i64, why: &str) -> Result<(), DbError> {
        let transaction = self.connection.unchecked_transaction()?;
        let changed = transaction.execute(
            "UPDATE uploads SET state = 'failed', error = ?3, asset_id = NULL, already = 0,
                trashed = 0, in_album = 0
             WHERE file_id = ?1 AND server = ?2 AND state = 'done'",
            params![file, server, why],
        )?;
        if changed > 0 {
            transaction.execute(
                "UPDATE files SET state = 'verified' WHERE id = ?1 AND state = 'uploaded'",
                [file],
            )?;
        }
        transaction.commit()?;
        Ok(())
    }

    /// How far the uploads of `import` got.
    pub(crate) fn uploads_of(&self, import: i64) -> Result<ImportUploads, DbError> {
        let mut uploads = self.connection.query_row(
            "SELECT i.upload_server, count(u.file_id), coalesce(sum(u.state = 'done'), 0),
                coalesce(sum(u.already), 0), coalesce(sum(u.trashed), 0),
                coalesce(sum(u.state = 'waiting'), 0),
                coalesce(sum(u.state = 'waiting' AND u.tries > 0), 0),
                coalesce(sum(u.file_id IS NULL
                    AND f.state IN ('verified', 'deleted_from_card')), 0),
                coalesce(sum(CASE WHEN u.file_id IS NOT NULL THEN f.size END), 0),
                coalesce(sum(CASE WHEN u.state = 'done' THEN f.size END), 0),
                coalesce(sum(u.state = 'done' AND u.trashed = 0 AND u.in_album = 0
                    AND i.upload_album IS NOT NULL), 0),
                i.upload_album,
                coalesce(sum(u.state <> 'failed' AND u.trashed = 0
                    AND trim(coalesce(f.session, '')) = ''
                    AND i.upload_album IS NOT NULL), 0),
                i.destination
             FROM imports i LEFT JOIN files f ON f.import_id = i.id
                LEFT JOIN uploads u ON u.file_id = f.id
             WHERE i.id = ?1",
            [import],
            |row| {
                let number = |at| row.get::<_, i64>(at).map(i64::cast_unsigned);
                Ok(ImportUploads {
                    server: row.get(0)?,
                    total: number(1)?,
                    done: number(2)?,
                    already: number(3)?,
                    trashed: number(4)?,
                    waiting: number(5)?,
                    tried: number(6)?,
                    others: number(7)?,
                    bytes: number(8)?,
                    bytes_done: number(9)?,
                    to_album: number(10)?,
                    album: row.get(11)?,
                    no_session: number(12)?,
                    destination: row.get(13)?,
                    to_stack: 0,
                    failed: Vec::new(),
                })
            },
        )?;
        let mut query = self.connection.prepare(
            "SELECT f.target_path, coalesce(u.error, '')
             FROM files f JOIN uploads u ON u.file_id = f.id
             WHERE f.import_id = ?1 AND u.state = 'failed' ORDER BY f.position",
        )?;
        let failed = query.query_map([import], |row| {
            Ok(FailedUpload {
                target_path: row.get(0)?,
                error: row.get(1)?,
            })
        })?;
        uploads.failed = failed.collect::<Result<_, _>>()?;
        uploads.to_stack = self.pairs("g.import_id = ?1", import)?.len() as u64;
        Ok(uploads)
    }

    /// The address of the server changed from `old` to `new` (D78): the
    /// files that waited for `old` wait for `new`, their tries forgotten,
    /// and their imports go there. Files uploaded already stay as they were.
    pub(crate) fn move_waiting(&self, old: &str, new: &str) -> Result<(), DbError> {
        let transaction = self.connection.unchecked_transaction()?;
        transaction.execute(
            "UPDATE imports SET upload_server = ?2
             WHERE id IN (SELECT f.import_id FROM uploads u JOIN files f ON f.id = u.file_id
                          WHERE u.server = ?1 AND u.state = 'waiting')",
            params![old, new],
        )?;
        transaction.execute(
            "UPDATE uploads SET server = ?2, tries = 0, tried_at = NULL
             WHERE server = ?1 AND state = 'waiting'",
            params![old, new],
        )?;
        transaction.commit()?;
        Ok(())
    }

    /// The verified files of `import` wait to go to `to`, also those deleted
    /// from the card since, whose copies are on disk, and those that failed
    /// or waited for another server too (D55). The server is asked again
    /// about those uploaded to another one, or through another address, and
    /// those it had in its trash (D90). A pair is stacked when both of its
    /// files go now or were to be stacked before (D109).
    pub(crate) fn queue_import(&self, import: i64, to: &UploadTo) -> Result<(), DbError> {
        let server = &to.server;
        let transaction = self.connection.unchecked_transaction()?;
        transaction.execute(
            "UPDATE imports SET upload_server = ?2, upload_album = ?3, upload_stacks = ?4
             WHERE id = ?1",
            params![import, server, to.album, to.stacks],
        )?;
        let again = "file_id IN (SELECT id FROM files WHERE import_id = ?1)
            AND (state IN ('waiting', 'failed')
                OR state = 'done' AND (server <> ?2 OR trashed = 1))";
        transaction.execute(
            &format!(
                "UPDATE files SET state = 'verified' WHERE state = 'uploaded'
                 AND id IN (SELECT file_id FROM uploads WHERE {again})"
            ),
            params![import, server],
        )?;
        transaction.execute(
            &format!(
                "UPDATE uploads SET state = 'waiting', server = ?2, error = NULL, tries = 0,
                    tried_at = NULL, asset_id = NULL, already = 0, trashed = 0, in_album = 0,
                    to_stack = (SELECT {HAS_ANOTHER} FROM files f WHERE f.id = file_id)
                 WHERE {again}"
            ),
            params![import, server],
        )?;
        transaction.execute(
            &format!(
                "INSERT INTO uploads (file_id, server, state, to_stack)
                 SELECT f.id, ?2, 'waiting', {HAS_ANOTHER} FROM files f
                 WHERE f.import_id = ?1 AND f.state IN ('verified', 'deleted_from_card')
                 ON CONFLICT (file_id) DO NOTHING"
            ),
            params![import, server],
        )?;
        if !to.stacks {
            transaction.execute(
                "UPDATE uploads SET to_stack = 0
                 WHERE file_id IN (SELECT id FROM files WHERE import_id = ?1)",
                [import],
            )?;
        }
        transaction.commit()?;
        Ok(())
    }

    /// Nothing of `import` is uploaded or to be (debug builds, for the
    /// tour).
    #[cfg(debug_assertions)]
    pub(crate) fn forget_uploads(&self, import: i64) -> Result<(), DbError> {
        self.connection.execute(
            "DELETE FROM uploads WHERE file_id IN (SELECT id FROM files WHERE import_id = ?1)",
            [import],
        )?;
        self.connection.execute(
            "UPDATE files SET state = 'verified' WHERE import_id = ?1 AND state = 'uploaded'",
            [import],
        )?;
        Ok(())
    }

    /// Where the copy of `file` is now: a rename may have moved it since
    /// it was read with its upload (D63).
    pub(crate) fn copy_of(&self, file: i64) -> Result<Option<PathBuf>, DbError> {
        Ok(self
            .connection
            .query_row(
                "SELECT i.destination, f.target_path
                 FROM files f JOIN imports i ON i.id = f.import_id WHERE f.id = ?1",
                [file],
                |row| {
                    let (destination, target): (String, String) = (row.get(0)?, row.get(1)?);
                    Ok(Path::new(&destination).join(target))
                },
            )
            .optional()?)
    }

    /// How many files of each import wait for their upload.
    pub(crate) fn waiting_by_import(&self) -> Result<HashMap<i64, u64>, DbError> {
        let mut query = self.connection.prepare(
            "SELECT f.import_id, count(*) FROM uploads u JOIN files f ON f.id = u.file_id
             WHERE u.state = 'waiting' GROUP BY f.import_id",
        )?;
        let rows = query.query_map([], |row| {
            Ok((row.get(0)?, row.get::<_, i64>(1)?.cast_unsigned()))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The files on `server` that are not in their album yet.
    pub(crate) fn files_for_albums(&self, server: &str) -> Result<Vec<ForAlbum>, DbError> {
        let mut query = self.connection.prepare(
            "SELECT f.id, u.asset_id, i.upload_album, f.taken, f.mtime_ns, f.session,
                f.shift
             FROM uploads u JOIN files f ON f.id = u.file_id
                JOIN imports i ON i.id = f.import_id
             WHERE u.server = ?1 AND u.state = 'done' AND u.trashed = 0 AND u.in_album = 0
                AND i.upload_album IS NOT NULL
             ORDER BY f.id",
        )?;
        let rows = query.query_map([server], |row| {
            Ok(ForAlbum {
                file: row.get(0)?,
                asset: row.get(1)?,
                album: row.get(2)?,
                taken: row.get(3)?,
                mtime_ns: row.get(4)?,
                session: row.get(5)?,
                shift: row.get(6)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The files are in their album, or have none to go to.
    pub(crate) fn mark_in_album(&self, files: &[i64]) -> Result<(), DbError> {
        let transaction = self.connection.unchecked_transaction()?;
        {
            let mut mark =
                transaction.prepare("UPDATE uploads SET in_album = 1 WHERE file_id = ?1")?;
            for file in files {
                mark.execute([file])?;
            }
        }
        transaction.commit()?;
        Ok(())
    }

    /// The RAW+JPG pairs on `server` that are to be stacks.
    pub(crate) fn pairs_to_stack(&self, server: &str) -> Result<Vec<Pair>, DbError> {
        self.pairs("v.server = ?1", server)
    }

    /// The pairs to be stacked among the uploads `v` of files `g` that
    /// `which` chooses by `value`: shots of a photo and its RAW file alone,
    /// both uploaded to one server that had neither (D109).
    fn pairs(&self, which: &str, value: impl ToSql) -> Result<Vec<Pair>, DbError> {
        let mut query = self.connection.prepare(&format!(
            "SELECT f.import_id, f.shot, f.id, f.source_path, u.server, u.asset_id
             FROM files f LEFT JOIN uploads u ON u.file_id = f.id AND u.state = 'done'
                AND u.already = 0 AND u.trashed = 0 AND u.to_stack = 1
             WHERE (f.import_id, f.shot) IN (SELECT g.import_id, g.shot
                FROM uploads v JOIN files g ON g.id = v.file_id
                WHERE {which} AND v.state = 'done' AND v.to_stack = 1)
             ORDER BY f.import_id, f.shot, f.position"
        ))?;
        let rows = query.query_map([value], |row| {
            let source: String = row.get(3)?;
            Ok(OfShot {
                shot: (row.get(0)?, row.get(1)?),
                file: row.get(2)?,
                kind: kind_of(Path::new(&source)),
                server: row.get(4)?,
                asset: row.get(5)?,
            })
        })?;
        let files: Vec<OfShot> = rows.collect::<Result<_, _>>()?;
        Ok(files
            .chunk_by(|a, b| a.shot == b.shot)
            .filter_map(pair_of)
            .collect())
    }

    /// The files of a pair are to be in no stack any more: it is made, or
    /// cannot be.
    pub(crate) fn mark_stacked(&self, pair: &Pair) -> Result<(), DbError> {
        self.connection.execute(
            "UPDATE uploads SET to_stack = 0 WHERE file_id IN (?1, ?2)",
            pair.files,
        )?;
        Ok(())
    }

    /// How many files wait for `server`, or are there and not in their
    /// album, and how many pairs there are to be stacked.
    pub(crate) fn left_for(&self, server: &str) -> Result<u64, DbError> {
        let waiting = self.waiting_for(server)?;
        let there = self.files_for_albums(server)?.len() + self.pairs_to_stack(server)?.len();
        Ok(waiting + there as u64)
    }

    /// How many files wait for `server`.
    pub(crate) fn waiting_for(&self, server: &str) -> Result<u64, DbError> {
        let waiting: i64 = self.connection.query_row(
            "SELECT count(*) FROM uploads WHERE server = ?1 AND state = 'waiting'",
            [server],
            |row| row.get(0),
        )?;
        Ok(waiting.cast_unsigned())
    }

    /// The state of the upload of each file of `import` in its order, with
    /// its error (tests and, in debug builds, the tour).
    #[cfg(any(test, debug_assertions))]
    pub(crate) fn upload_states(
        &self,
        import: i64,
    ) -> Result<Vec<(String, Option<String>)>, DbError> {
        let mut query = self.connection.prepare(
            "SELECT u.state, u.error FROM files f JOIN uploads u ON u.file_id = f.id
             WHERE f.import_id = ?1 ORDER BY f.position",
        )?;
        let rows = query.query_map([import], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }
}

/// A file of a shot, with where it is when it can be in a stack.
struct OfShot {
    shot: (i64, i64),
    file: i64,
    kind: Option<Kind>,
    server: Option<String>,
    asset: Option<String>,
}

/// The pair these files of one shot are, when they are one and can be
/// stacked.
fn pair_of(shot: &[OfShot]) -> Option<Pair> {
    let [a, b] = shot else {
        return None;
    };
    let (photo, raw) = match (a.kind?, b.kind?) {
        (Kind::Photo, Kind::Raw) => (a, b),
        (Kind::Raw, Kind::Photo) => (b, a),
        // A Live Photo, which Immich puts together itself.
        _ => return None,
    };
    if photo.server != raw.server {
        return None;
    }
    Some(Pair {
        files: [photo.file, raw.file],
        assets: [photo.asset.clone()?, raw.asset.clone()?],
    })
}

#[cfg(test)]
mod tests {
    use super::super::tests::{file, import, verified};
    use super::super::{FileState, MIGRATIONS, NewImport, migrate};
    use super::*;
    use crate::testutil::TestDir;

    const SERVER: &str = "https://photos.example.org";
    const OLD: &str = "https://old.example.org";

    fn database(dir: &TestDir) -> Database {
        Database::open(&dir.path().join("harvest.sqlite3")).unwrap()
    }

    fn to(server: &str) -> UploadTo {
        UploadTo {
            server: server.to_owned(),
            album: Some("{date}".to_owned()),
            stacks: false,
        }
    }

    fn to_server(server: Option<&str>) -> NewImport {
        NewImport {
            upload: server.map(to),
            ..import()
        }
    }

    fn states(database: &Database, import: i64) -> Vec<FileState> {
        let files = database.files(import).unwrap();
        files.iter().map(|f| f.state).collect()
    }

    /// A file waits from its verification on, one that was there too; a
    /// file that failed and one of an import not to be uploaded do not.
    #[test]
    fn a_verified_file_waits_for_the_server_of_its_import() {
        let dir = TestDir::new();
        let mut database = database(&dir);
        let names = ["a.JPG", "b.JPG", "c.JPG", "d.JPG"];
        let plan = |_| names.iter().map(|name| file(0, name)).collect();
        let id = database
            .plan_import(&to_server(Some(SERVER)), 0, plan)
            .unwrap();
        let files = database.files(id).unwrap();
        assert_eq!(database.waiting_for(SERVER).unwrap(), 0);
        let check = |file: i64, target: &str, duplicate| {
            let copy = verified(target, "aa", duplicate, None);
            database.mark_verified(file, &copy).unwrap();
        };
        check(files[0].id, "2026/a.JPG", false);
        check(files[1].id, "2026/b.JPG", true);
        database.mark_error(files[2].id, "source: EIO").unwrap();
        let waiting = database.waiting_uploads(SERVER).unwrap();
        assert_eq!(
            waiting[0],
            Upload {
                file: files[0].id,
                import: id,
                destination: "/home/u/Obrazy".into(),
                copy: "/home/u/Obrazy/2026/a.JPG".into(),
                size: 1000,
                sha1: "aa".to_owned(),
                tries: 0,
                tried_at: None
            }
        );
        // One that could not go is behind the others, until that is
        // forgotten; none waits for another server.
        let order = |database: &Database| -> Vec<i64> {
            let waiting = database.waiting_uploads(SERVER).unwrap();
            waiting.iter().map(|u| u.file).collect()
        };
        assert_eq!(order(&database), [files[0].id, files[1].id]);
        database.upload_tried(SERVER, files[0].id, 77).unwrap();
        assert_eq!(order(&database), [files[1].id, files[0].id]);
        let tried = &database.waiting_uploads(SERVER).unwrap()[1];
        assert_eq!((tried.tries, tried.tried_at), (1, Some(77)));
        database.forget_upload_tries(SERVER).unwrap();
        assert_eq!(order(&database), [files[0].id, files[1].id]);
        let other = database.waiting_uploads("https://other.example.org");
        assert!(other.unwrap().is_empty());

        let silent = database
            .plan_import(&to_server(None), 0, |_| vec![file(0, "e.JPG")])
            .unwrap();
        let file = database.files(silent).unwrap()[0].id;
        let copy = verified("2026/e.JPG", "ee", false, None);
        database.mark_verified(file, &copy).unwrap();
        assert_eq!(database.waiting_for(SERVER).unwrap(), 2);
    }

    /// The address changed: what waited for the old one waits for the new
    /// one, without its tries, and its import goes there; what was uploaded
    /// stays noted for the old one.
    #[test]
    fn the_files_that_waited_for_a_changed_address_wait_for_the_new_one() {
        let dir = TestDir::new();
        let mut database = database(&dir);
        let names = ["a.JPG", "b.JPG", "c.JPG"];
        let plan = |_| names.iter().map(|name| file(0, name)).collect();
        let id = database
            .plan_import(&to_server(Some(OLD)), 0, plan)
            .unwrap();
        let files = database.files(id).unwrap();
        for (file, target) in files.iter().zip(["2026/a.JPG", "2026/b.JPG", "2026/c.JPG"]) {
            let copy = verified(target, target, false, None);
            database.mark_verified(file.id, &copy).unwrap();
        }
        let sent = Uploaded {
            asset: "asset-1",
            already: false,
            trashed: false,
        };
        database.upload_done(OLD, files[0].id, &sent).unwrap();
        database.upload_tried(OLD, files[1].id, 77).unwrap();
        database.move_waiting(OLD, SERVER).unwrap();
        let waiting = database.waiting_uploads(SERVER).unwrap();
        let moved: Vec<(i64, usize, Option<i64>)> = (waiting.iter())
            .map(|u| (u.file, u.tries, u.tried_at))
            .collect();
        assert_eq!(moved, [(files[1].id, 0, None), (files[2].id, 0, None)]);
        assert!(database.waiting_uploads(OLD).unwrap().is_empty());
        let server: String = (database.connection)
            .query_row(
                "SELECT upload_server FROM imports WHERE id = ?1",
                [id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(server, SERVER);
        let done: String = (database.connection)
            .query_row(
                "SELECT server FROM uploads WHERE file_id = ?1",
                [files[0].id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(done, OLD);
    }

    /// The wait and the verification are one transaction: without the one
    /// there is not the other.
    #[test]
    fn a_file_that_cannot_wait_is_not_verified() {
        let dir = TestDir::new();
        let mut database = database(&dir);
        let id = database
            .plan_import(&to_server(Some(SERVER)), 0, |_| vec![file(0, "a.JPG")])
            .unwrap();
        let file = database.files(id).unwrap()[0].id;
        database
            .connection
            .execute_batch(
                "CREATE TRIGGER full BEFORE INSERT ON uploads
                 BEGIN SELECT RAISE(ABORT, 'full'); END;",
            )
            .unwrap();
        let copy = verified("2026/a.JPG", "aa", false, None);
        assert!(database.mark_verified(file, &copy).is_err());
        assert_eq!(states(&database, id), [FileState::Pending]);
        assert_eq!(database.waiting_for(SERVER).unwrap(), 0);
    }

    #[test]
    fn an_upload_is_done_or_failed_once() {
        let dir = TestDir::new();
        let mut database = database(&dir);
        let names = ["a.JPG", "b.JPG", "c.JPG"];
        let plan = |_| names.iter().map(|name| file(0, name)).collect();
        let id = database
            .plan_import(&to_server(Some(SERVER)), 0, plan)
            .unwrap();
        let files: Vec<i64> = database.files(id).unwrap().iter().map(|f| f.id).collect();
        for file in &files {
            let target = format!("2026/{file}.JPG");
            let copy = verified(&target, "aa", false, None);
            database.mark_verified(*file, &copy).unwrap();
        }
        let sent = Uploaded {
            asset: "asset-1",
            already: false,
            trashed: false,
        };
        database.upload_done(SERVER, files[0], &sent).unwrap();
        // One in the trash of the server is not uploaded (D54).
        let trashed = Uploaded {
            asset: "asset-2",
            already: true,
            trashed: true,
        };
        database.upload_done(SERVER, files[1], &trashed).unwrap();
        database.upload_failed(SERVER, files[2], "missing").unwrap();
        assert_eq!(
            states(&database, id),
            [
                FileState::Uploaded,
                FileState::Verified,
                FileState::Verified
            ]
        );
        assert_eq!(
            database.upload_states(id).unwrap(),
            [
                ("done".to_owned(), None),
                ("done".to_owned(), None),
                ("failed".to_owned(), Some("missing".to_owned()))
            ]
        );
        assert_eq!(database.waiting_for(SERVER).unwrap(), 0);
        // Not again, and not for another server.
        let before = database.upload_states(id).unwrap();
        database.upload_done(SERVER, files[2], &sent).unwrap();
        database.upload_failed(SERVER, files[0], "missing").unwrap();
        assert_eq!(database.upload_states(id).unwrap(), before);
    }

    /// An import is queued on a click: its verified files, those that
    /// failed and those that waited for another server; what is on the
    /// server stays so.
    #[test]
    fn an_import_is_queued_again_on_a_click() {
        let dir = TestDir::new();
        let mut database = database(&dir);
        let names = ["a.JPG", "b.JPG", "c.JPG", "d.JPG", "e.JPG"];
        let plan = |_| names.iter().map(|name| file(0, name)).collect();
        let id = database.plan_import(&to_server(None), 0, plan).unwrap();
        let files: Vec<i64> = database.files(id).unwrap().iter().map(|f| f.id).collect();
        for file in &files[..4] {
            let target = format!("2026/{file}.JPG");
            let copy = verified(&target, "aa", false, None);
            database.mark_verified(*file, &copy).unwrap();
        }
        database.mark_error(files[4], "source: EIO").unwrap();
        let uploads = database.uploads_of(id).unwrap();
        assert_eq!((uploads.total, uploads.others), (0, 4));
        assert_eq!(uploads.server, None);

        database.queue_import(id, &to(OLD)).unwrap();
        let sent = Uploaded {
            asset: "asset-1",
            already: false,
            trashed: false,
        };
        database.upload_done(OLD, files[0], &sent).unwrap();
        let there = Uploaded {
            asset: "asset-2",
            already: true,
            trashed: true,
        };
        database.upload_done(OLD, files[1], &there).unwrap();
        database.upload_failed(OLD, files[2], "changed").unwrap();
        let uploads = database.uploads_of(id).unwrap();
        let failed = FailedUpload {
            target_path: format!("2026/{}.JPG", files[2]),
            error: "changed".to_owned(),
        };
        assert_eq!(
            uploads,
            ImportUploads {
                server: Some(OLD.to_owned()),
                destination: uploads.destination.clone(),
                total: 4,
                done: 2,
                already: 1,
                trashed: 1,
                waiting: 1,
                tried: 0,
                to_album: 1,
                album: Some("{date}".to_owned()),
                to_stack: 0,
                no_session: 2,
                others: 0,
                bytes: 4000,
                bytes_done: 2000,
                failed: vec![failed],
            }
        );

        // Those uploaded to the old one, or in its trash, are asked about
        // again (D90).
        database.queue_import(id, &to(SERVER)).unwrap();
        let uploads = database.uploads_of(id).unwrap();
        assert_eq!((uploads.done, uploads.waiting, uploads.trashed), (0, 4, 0));
        assert_eq!(uploads.server.as_deref(), Some(SERVER));
        assert!(uploads.failed.is_empty());
        let waiting: Vec<i64> = database
            .waiting_uploads(SERVER)
            .unwrap()
            .iter()
            .map(|u| u.file)
            .collect();
        assert_eq!(waiting, files[..4]);
        assert_eq!(database.waiting_for(OLD).unwrap(), 0);
        // The Log lists how many wait.
        let listed = database.imports().unwrap();
        assert_eq!((listed[0].files, listed[0].waiting), (5, 4));
        let waiting = database.waiting_by_import().unwrap();
        assert_eq!(waiting, HashMap::from([(id, 4)]));
    }

    /// The files on the server are for the album their import was planned
    /// with, until they are in it; not those of its trash.
    #[test]
    fn the_files_on_the_server_are_for_the_album_of_their_import() {
        let dir = TestDir::new();
        let mut database = database(&dir);
        let plan = |_| vec![file(0, "a.JPG"), file(0, "b.JPG"), file(0, "c.JPG")];
        let id = database
            .plan_import(&to_server(Some(SERVER)), 0, plan)
            .unwrap();
        let files: Vec<i64> = database.files(id).unwrap().iter().map(|f| f.id).collect();
        for (i, file) in files.iter().enumerate() {
            let target = format!("2026/{file}.JPG");
            let copy = verified(&target, "aa", false, None);
            database.mark_verified(*file, &copy).unwrap();
            let there = Uploaded {
                asset: "asset-1",
                already: false,
                trashed: i == 1,
            };
            if i < 2 {
                database.upload_done(SERVER, *file, &there).unwrap();
            }
        }
        let expected = ForAlbum {
            file: files[0],
            asset: "asset-1".to_owned(),
            album: "{date}".to_owned(),
            taken: Some("2026-10-25 09:05:12".to_owned()),
            shift: 0,
            mtime_ns: 1_790_000_000_000_000_001,
            session: None,
        };
        assert_eq!(database.files_for_albums(SERVER).unwrap(), [expected]);
        assert_eq!(database.left_for(SERVER).unwrap(), 2);
        let other = database.files_for_albums("https://other.example.org");
        assert_eq!(other.unwrap(), []);
        database.mark_in_album(&files[..1]).unwrap();
        assert_eq!(database.files_for_albums(SERVER).unwrap(), []);
        assert_eq!(database.uploads_of(id).unwrap().to_album, 0);
        assert_eq!(database.left_for(SERVER).unwrap(), 1);
    }

    #[test]
    fn a_database_of_version_8_has_nothing_to_upload() {
        let dir = TestDir::new();
        let path = dir.path().join("harvest.sqlite3");
        {
            let mut connection = Connection::open(&path).unwrap();
            migrate(&mut connection, &MIGRATIONS[..8]).unwrap();
            connection
                .execute_batch(
                    "INSERT INTO imports (id, started_at, source_kind, source_label, source_path,
                        destination, pattern, state)
                     VALUES (1, 1, 'card', 'A', '/a', '/b', 'p', 'finished');
                     INSERT INTO files (id, import_id, position, shot, source_path, size, mtime_ns,
                        target_path, sha1, state)
                     VALUES (1, 1, 0, 0, 'a.JPG', 1, 1, 'a.JPG', 'aa', 'verified');",
                )
                .unwrap();
        }
        let database = Database::open(&path).unwrap();
        assert_eq!(database.waiting_for(SERVER).unwrap(), 0);
        assert!(database.upload_states(1).unwrap().is_empty());
        assert_eq!(states(&database, 1), [FileState::Verified]);
    }

    /// Pairs uploaded by 0.8 are to be in no stack, also once the stacks
    /// are turned on and “Upload Now” is pressed (D109).
    #[test]
    fn a_database_of_version_16_has_nothing_to_stack() {
        let dir = TestDir::new();
        let path = dir.path().join("harvest.sqlite3");
        {
            let mut connection = Connection::open(&path).unwrap();
            migrate(&mut connection, &MIGRATIONS[..16]).unwrap();
            connection
                .execute_batch(
                    "INSERT INTO imports (id, started_at, source_kind, source_label, source_path,
                        destination, pattern, state, upload_server)
                     VALUES (1, 1, 'card', 'A', '/a', '/b', 'p', 'finished',
                        'https://photos.example.org');
                     INSERT INTO files (id, import_id, position, shot, source_path, size, mtime_ns,
                        target_path, sha1, state)
                     VALUES (1, 1, 0, 0, 'a.JPG', 1, 1, 'a.JPG', 'aa', 'uploaded'),
                        (2, 1, 1, 0, 'a.RW2', 1, 1, 'a.RW2', 'bb', 'uploaded');
                     INSERT INTO uploads (file_id, server, state, asset_id)
                     VALUES (1, 'https://photos.example.org', 'done', 'asset-1'),
                        (2, 'https://photos.example.org', 'done', 'asset-2');",
                )
                .unwrap();
        }
        let database = Database::open(&path).unwrap();
        assert_eq!(database.left_for(SERVER).unwrap(), 0);
        let stacks = UploadTo {
            stacks: true,
            ..to(SERVER)
        };
        database.queue_import(1, &stacks).unwrap();
        assert_eq!(database.pairs_to_stack(SERVER).unwrap(), []);
        assert_eq!(database.uploads_of(1).unwrap().to_stack, 0);
    }
}
