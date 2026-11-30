// SPDX-License-Identifier: GPL-3.0-or-later

//! The queue of the files to upload to an Immich server (D52): a verified
//! file of an import that is to be uploaded waits from the transaction that
//! verified it on.

use std::path::{Path, PathBuf};

use rusqlite::{Connection, params};

use super::{Database, DbError};

/// A file that waits for its upload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Upload {
    pub file: i64,
    /// The copy on disk.
    pub copy: PathBuf,
    pub size: u64,
    /// The sum the import verified.
    pub sha1: String,
}

/// What the server has of a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Uploaded<'a> {
    /// Its name on the server.
    pub asset: &'a str,
    /// The server had it before.
    pub already: bool,
    /// It is in the trash there, so it does not count as uploaded (D54).
    pub trashed: bool,
}

/// A file just verified waits for the server its import is to go to, if
/// any; in the transaction of its verification.
pub(super) fn wait(connection: &Connection, file: i64) -> Result<(), rusqlite::Error> {
    connection.execute(
        "INSERT INTO uploads (file_id, server, state)
         SELECT f.id, i.upload_server, 'waiting'
         FROM files f JOIN imports i ON i.id = f.import_id
         WHERE f.id = ?1 AND i.upload_server IS NOT NULL
         ON CONFLICT (file_id) DO NOTHING",
        [file],
    )?;
    Ok(())
}

impl Database {
    /// The files that wait for `server`, at most `limit`, after the file
    /// `after` in the order of their verification.
    pub fn waiting_uploads(
        &self,
        server: &str,
        after: i64,
        limit: usize,
    ) -> Result<Vec<Upload>, DbError> {
        let mut query = self.connection.prepare(
            "SELECT f.id, i.destination, f.target_path, f.size, f.sha1
             FROM uploads u JOIN files f ON f.id = u.file_id
                JOIN imports i ON i.id = f.import_id
             WHERE u.server = ?1 AND u.state = 'waiting' AND f.id > ?2
             ORDER BY f.id LIMIT ?3",
        )?;
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        let rows = query.query_map(params![server, after, limit], |row| {
            let destination: String = row.get(1)?;
            let target: String = row.get(2)?;
            Ok(Upload {
                file: row.get(0)?,
                copy: Path::new(&destination).join(target),
                size: row.get::<_, i64>(3)?.cast_unsigned(),
                sha1: row.get(4)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The server has the file. Unless it is in the trash there, its state
    /// says so too.
    pub fn upload_done(&self, file: i64, uploaded: &Uploaded<'_>) -> Result<(), DbError> {
        let transaction = self.connection.unchecked_transaction()?;
        self.change(
            file,
            "UPDATE uploads SET state = 'done', asset_id = ?2, already = ?3, trashed = ?4,
                error = NULL
             WHERE file_id = ?1 AND state = 'waiting'",
            params![file, uploaded.asset, uploaded.already, uploaded.trashed],
        )?;
        if !uploaded.trashed {
            transaction.execute(
                "UPDATE files SET state = 'uploaded' WHERE id = ?1 AND state = 'verified'",
                [file],
            )?;
        }
        transaction.commit()?;
        Ok(())
    }

    /// The file cannot be uploaded, for this reason.
    pub fn upload_failed(&self, file: i64, error: &str) -> Result<(), DbError> {
        self.change(
            file,
            "UPDATE uploads SET state = 'failed', error = ?2
             WHERE file_id = ?1 AND state = 'waiting'",
            params![file, error],
        )
    }

    /// How many files wait for `server`.
    pub fn waiting_for(&self, server: &str) -> Result<u64, DbError> {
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
    pub fn upload_states(&self, import: i64) -> Result<Vec<(String, Option<String>)>, DbError> {
        let mut query = self.connection.prepare(
            "SELECT u.state, u.error FROM files f JOIN uploads u ON u.file_id = f.id
             WHERE f.import_id = ?1 ORDER BY f.position",
        )?;
        let rows = query.query_map([import], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{file, import, verified};
    use super::super::{FileState, MIGRATIONS, NewImport, migrate};
    use super::*;
    use crate::testutil::TestDir;

    const SERVER: &str = "https://photos.example.org";

    fn database(dir: &TestDir) -> Database {
        Database::open(&dir.path().join("harvest.sqlite3")).unwrap()
    }

    fn to_server(server: Option<&str>) -> NewImport {
        NewImport {
            upload: server.map(str::to_owned),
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
        let waiting = database.waiting_uploads(SERVER, 0, 10).unwrap();
        assert_eq!(
            waiting[0],
            Upload {
                file: files[0].id,
                copy: "/home/u/Obrazy/2026/a.JPG".into(),
                size: 1000,
                sha1: "aa".to_owned()
            }
        );
        assert_eq!(waiting.len(), 2);
        // In turn, and none of another server.
        let next = database.waiting_uploads(SERVER, files[0].id, 1).unwrap();
        assert_eq!(next[0].file, files[1].id);
        let other = database.waiting_uploads("https://other.example.org", 0, 10);
        assert!(other.unwrap().is_empty());

        let silent = database
            .plan_import(&to_server(None), 0, |_| vec![file(0, "e.JPG")])
            .unwrap();
        let file = database.files(silent).unwrap()[0].id;
        let copy = verified("2026/e.JPG", "ee", false, None);
        database.mark_verified(file, &copy).unwrap();
        assert_eq!(database.waiting_for(SERVER).unwrap(), 2);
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
        database.upload_done(files[0], &sent).unwrap();
        // One in the trash of the server is not uploaded (D54).
        let trashed = Uploaded {
            asset: "asset-2",
            already: true,
            trashed: true,
        };
        database.upload_done(files[1], &trashed).unwrap();
        database.upload_failed(files[2], "missing").unwrap();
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
        assert!(database.upload_done(files[2], &sent).is_err());
        assert!(database.upload_failed(files[0], "missing").is_err());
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
}
