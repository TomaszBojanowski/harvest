// SPDX-License-Identifier: GPL-3.0-or-later

//! What the database says of deleting the files of an import from its card
//! (D56, D57). A deletion is written down before its first file, and a file
//! only once it is gone, so that after a crash it is known that some may be
//! gone without a word.

use std::path::{Path, PathBuf};

use rusqlite::params;

use super::renames::lexical;
use super::{Database, DbError, FileState, ImportState, unknown_state};
use crate::deletion::gate::COPY_CHANGED;

/// A file of an import, as its deletion needs it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CardFile {
    pub(crate) id: i64,
    pub(crate) state: FileState,
    /// Relative to the root of the card.
    pub(crate) source_path: String,
    pub(crate) size: u64,
    /// The time of the file on the card, as planned.
    pub(crate) mtime_ns: i64,
    pub(crate) sha1: Option<String>,
    /// Its error or warning.
    pub(crate) issue: Option<String>,
    pub(crate) source_changed: bool,
    /// At its deletion the file on the card was not the one of the plan.
    pub(crate) stays: bool,
    pub(crate) copy: PathBuf,
    /// The time of the copy when it was verified; none when the copy is
    /// known to be another by now.
    pub(crate) copy_mtime_ns: Option<i64>,
    /// The server has it, not in its trash.
    pub(crate) uploaded: bool,
    /// Its upload failed, or the server has it in its trash.
    pub(crate) upload_failed: bool,
}

impl CardFile {
    /// Its copy was verified, and it was not deleted yet.
    pub(crate) fn is_left(&self) -> bool {
        self.state.has_copy() && self.state != FileState::DeletedFromCard
    }
}

/// An import whose files may be deleted from its card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CardImport {
    /// It is from a card, not a folder.
    pub(crate) card: bool,
    pub(crate) finished: bool,
    pub(crate) files: Vec<CardFile>,
}

impl Database {
    /// The files of `import`, with what `server` has of them.
    pub(crate) fn card_import(
        &self,
        import: i64,
        server: Option<&str>,
    ) -> Result<CardImport, DbError> {
        let (kind, state, destination, uuid): (String, String, String, Option<String>) =
            self.connection.query_row(
                "SELECT source_kind, state, destination, source_uuid FROM imports WHERE id = ?1",
                [import],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )?;
        let mut on_disk = self
            .connection
            .prepare("SELECT size, mtime_ns, sha1 FROM on_disk WHERE path = ?1")?;
        let mut query = self.connection.prepare(
            "SELECT f.id, f.state, f.source_path, f.size, f.mtime_ns, f.sha1, f.error,
                f.source_changed, f.target_path, f.stays,
                coalesce(u.state = 'done' AND u.trashed = 0 AND u.server = ?2, 0),
                coalesce(u.state = 'failed' OR (u.state = 'done' AND u.trashed = 1), 0)
             FROM files f LEFT JOIN uploads u ON u.file_id = f.id
             WHERE f.import_id = ?1 ORDER BY f.position",
        )?;
        let rows = query.query_map(params![import, server], |row| {
            let state: String = row.get(1)?;
            let target: String = row.get(8)?;
            Ok(CardFile {
                id: row.get(0)?,
                state: FileState::parse(&state).ok_or_else(|| unknown_state(1))?,
                source_path: row.get(2)?,
                size: row.get::<_, i64>(3)?.cast_unsigned(),
                mtime_ns: row.get(4)?,
                sha1: row.get(5)?,
                issue: row.get(6)?,
                source_changed: row.get(7)?,
                // As the photos on disk have it, also after a rename took
                // it out of the folder of its import (D63).
                copy: lexical(&Path::new(&destination).join(target)),
                copy_mtime_ns: None,
                stays: row.get(9)?,
                uploaded: row.get(10)?,
                upload_failed: row.get(11)?,
            })
        })?;
        let mut files = rows.collect::<Result<Vec<_>, _>>()?;
        for file in &mut files {
            let mut rows = on_disk.query([file.copy.to_string_lossy()])?;
            let Some(row) = rows.next()? else { continue };
            let (size, time): (i64, Option<i64>) = (row.get(0)?, row.get(1)?);
            let sum: Option<String> = row.get(2)?;
            if size.cast_unsigned() == file.size && sum.is_some() && sum == file.sha1 {
                file.copy_mtime_ns = time;
            }
        }
        // Nothing is deleted from an iPhone, whose UDID is the UUID of its
        // files (D96).
        let phone = uuid.as_deref().is_some_and(crate::phone::is_udid);
        Ok(CardImport {
            card: kind == "card" && !phone,
            finished: ImportState::parse(&state) == Some(ImportState::Finished),
            files,
        })
    }

    /// Files of `import` are about to be deleted from its card.
    pub(crate) fn deletion_starts(&self, import: i64, now: i64) -> Result<(), DbError> {
        self.connection.execute(
            "UPDATE imports SET deleting_at = ?2 WHERE id = ?1",
            params![import, now],
        )?;
        Ok(())
    }

    /// The file is not on the card any more.
    pub(crate) fn deleted_from_card(&self, file: i64, now: i64) -> Result<(), DbError> {
        self.change(
            file,
            "UPDATE files SET state = 'deleted_from_card', deleted_at = ?2
             WHERE id = ?1 AND state IN ('verified', 'uploaded')",
            params![file, now],
        )
    }

    /// The file on the card is not the one of the plan: it stays there.
    pub(crate) fn stays_on_card(&self, file: i64) -> Result<(), DbError> {
        self.change(
            file,
            "UPDATE files SET stays = 1 WHERE id = ?1 AND state IN ('verified', 'uploaded')",
            params![file],
        )
    }

    /// The copy of the file has another sum than that of the import: the
    /// gate stays closed.
    pub(crate) fn copy_changed(&self, file: i64) -> Result<(), DbError> {
        self.change(
            file,
            "UPDATE files SET error = ?2 WHERE id = ?1 AND state IN ('verified', 'uploaded')",
            params![file, COPY_CHANGED],
        )
    }

    /// The deletion ended with each file written down; its time is kept once
    /// all of them are gone, but those that stay.
    pub(crate) fn deletion_ends(&self, import: i64, now: i64) -> Result<(), DbError> {
        self.connection.execute(
            "UPDATE imports SET deleting_at = NULL, deleted_at = CASE WHEN NOT EXISTS
                (SELECT 1 FROM files
                    WHERE import_id = ?1 AND state <> 'deleted_from_card' AND stays = 0)
                AND EXISTS
                (SELECT 1 FROM files WHERE import_id = ?1 AND state = 'deleted_from_card')
                THEN ?2 ELSE deleted_at END
             WHERE id = ?1",
            params![import, now],
        )?;
        Ok(())
    }

    /// The imports whose deletion did not end: some of their files may be
    /// gone without being written down.
    pub(crate) fn deletions_broken_off(&self) -> Result<Vec<i64>, DbError> {
        let mut query = self
            .connection
            .prepare("SELECT id FROM imports WHERE deleting_at IS NOT NULL ORDER BY id")?;
        let rows = query.query_map([], |row| row.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// When the files of `import` were deleted, all but those that stay.
    pub(crate) fn deleted_at(&self, import: i64) -> Result<Option<i64>, DbError> {
        Ok(self.connection.query_row(
            "SELECT deleted_at FROM imports WHERE id = ?1",
            [import],
            |row| row.get(0),
        )?)
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{file, import, verified};
    use super::super::{NewImport, UploadTo, Uploaded};
    use super::*;
    use crate::testutil::TestDir;

    const SERVER: &str = "https://photos.example.org";

    /// An import of two files, the first of them verified.
    fn database(dir: &TestDir) -> (Database, i64) {
        let mut database = Database::open(&dir.path().join("harvest.sqlite3")).unwrap();
        let new = NewImport {
            upload: Some(UploadTo {
                server: SERVER.to_owned(),
                album: None,
                stacks: false,
            }),
            ..import()
        };
        let plan = |_| vec![file(0, "a.JPG"), file(1, "b.JPG")];
        let id = database.plan_import(&new, 0, plan).unwrap();
        let first = database.files(id).unwrap()[0].id;
        let mut copy = verified("2026/a.JPG", "aa", false, None);
        copy.copy = Path::new("/home/u/Obrazy/2026/a.JPG");
        database.mark_verified(first, &copy).unwrap();
        (database, id)
    }

    #[test]
    fn nothing_of_an_iphone_can_be_deleted() {
        let dir = TestDir::new();
        let mut database = Database::open(&dir.path().join("harvest.sqlite3")).unwrap();
        let of = |uuid: &str| NewImport {
            source_uuid: Some(uuid.to_owned()),
            ..import()
        };
        let plan = |_| vec![file(0, "a.JPG")];
        let card = database.plan_import(&of("1234-ABCD"), 0, plan).unwrap();
        let phone = (database.plan_import(&of("00008110-000A1234ABCD801E"), 0, plan)).unwrap();
        assert!(database.card_import(card, None).unwrap().card);
        assert!(!database.card_import(phone, None).unwrap().card);
        let listing = |id| database.import_listing(id).unwrap().unwrap();
        assert!(!listing(card).is_phone() && listing(phone).is_phone());
    }

    #[test]
    fn the_files_of_a_card_have_their_copies_as_they_were_verified() {
        let dir = TestDir::new();
        let (database, id) = database(&dir);
        let found = database.card_import(id, None).unwrap();
        assert!(found.card && !found.finished);
        let copies: Vec<_> = found.files.iter().map(|f| f.copy_mtime_ns).collect();
        assert_eq!(copies, [Some(7), None]);
        let first = &found.files[0];
        assert_eq!(first.source_path, "DCIM/100/a.JPG");
        assert_eq!(first.copy, Path::new("/home/u/Obrazy/2026/a.JPG"));
        assert_eq!((first.state, first.size), (FileState::Verified, 1000));
        // Looked through since, it is another file by now.
        database
            .connection
            .execute("UPDATE on_disk SET sha1 = NULL, mtime_ns = 9", [])
            .unwrap();
        let found = database.card_import(id, None).unwrap();
        assert_eq!(found.files[0].copy_mtime_ns, None);
    }

    #[test]
    fn a_file_counts_as_uploaded_on_this_server_and_not_in_its_trash() {
        let dir = TestDir::new();
        let (database, id) = database(&dir);
        let file = database.files(id).unwrap()[0].id;
        let uploaded = |server| database.card_import(id, server).unwrap().files[0].uploaded;
        assert!(!uploaded(Some(SERVER)));
        let there = |trashed| Uploaded {
            asset: "asset-1",
            already: false,
            trashed,
        };
        database.upload_done(SERVER, file, &there(false)).unwrap();
        assert!(uploaded(Some(SERVER)));
        assert!(!uploaded(Some("https://other.example.org")));
        assert!(!uploaded(None));
        database
            .connection
            .execute("UPDATE uploads SET state = 'waiting'", [])
            .unwrap();
        database.upload_done(SERVER, file, &there(true)).unwrap();
        assert!(!uploaded(Some(SERVER)));
    }

    /// A file found in the trash of the server, or whose upload failed, is
    /// not uploaded by itself: the gate tells it apart from one that waits.
    #[test]
    fn a_file_in_the_trash_or_failed_is_not_one_that_waits() {
        let dir = TestDir::new();
        let (database, id) = database(&dir);
        let file = database.files(id).unwrap()[0].id;
        let failed = || database.card_import(id, Some(SERVER)).unwrap().files[0].upload_failed;
        assert!(!failed());
        let in_trash = Uploaded {
            asset: "asset-1",
            already: true,
            trashed: true,
        };
        database.upload_done(SERVER, file, &in_trash).unwrap();
        assert!(failed());
        database.lost_on_server(SERVER, file, "gone").unwrap();
        assert!(failed());
    }

    #[test]
    fn a_file_in_a_state_not_known_is_an_error() {
        let dir = TestDir::new();
        let (database, id) = database(&dir);
        // Past the check of the schema, as a newer version could write it.
        let unknown = "PRAGMA ignore_check_constraints = ON;
            UPDATE files SET state = 'kept' WHERE position = 1;";
        database.connection.execute_batch(unknown).unwrap();
        assert!(database.card_import(id, None).is_err());
    }

    #[test]
    fn a_deletion_that_did_not_end_is_known() {
        let dir = TestDir::new();
        let (database, id) = database(&dir);
        let files: Vec<i64> = database.files(id).unwrap().iter().map(|f| f.id).collect();
        assert!(database.deletions_broken_off().unwrap().is_empty());
        database.deletion_starts(id, 100).unwrap();
        assert_eq!(database.deletions_broken_off().unwrap(), [id]);
        database.deleted_from_card(files[0], 101).unwrap();
        // Only a file with its copy, and once.
        assert!(database.deleted_from_card(files[0], 102).is_err());
        assert!(database.deleted_from_card(files[1], 102).is_err());
        assert!(database.copy_changed(files[1]).is_err());
        database.deletion_ends(id, 103).unwrap();
        assert!(database.deletions_broken_off().unwrap().is_empty());
        assert_eq!(database.deleted_at(id).unwrap(), None);
        let mut copy = verified("2026/b.JPG", "bb", false, None);
        copy.copy = Path::new("/home/u/Obrazy/2026/b.JPG");
        database.mark_verified(files[1], &copy).unwrap();
        database.copy_changed(files[1]).unwrap();
        let issue = &database.card_import(id, None).unwrap().files[1].issue;
        assert_eq!(issue.as_deref(), Some(COPY_CHANGED));
        database.deletion_starts(id, 200).unwrap();
        database.deleted_from_card(files[1], 201).unwrap();
        database.deletion_ends(id, 202).unwrap();
        assert_eq!(database.deleted_at(id).unwrap(), Some(202));
    }

    /// A file that stays on the card is no reason to wait for it.
    #[test]
    fn a_file_that_stays_does_not_keep_the_deletion_open() {
        let dir = TestDir::new();
        let (database, id) = database(&dir);
        let files: Vec<i64> = database.files(id).unwrap().iter().map(|f| f.id).collect();
        let mut copy = verified("2026/b.JPG", "bb", false, None);
        copy.copy = Path::new("/home/u/Obrazy/2026/b.JPG");
        // Only a file with its copy stays.
        assert!(database.stays_on_card(files[1]).is_err());
        database.mark_verified(files[1], &copy).unwrap();
        for file in &files {
            database.stays_on_card(*file).unwrap();
        }
        database.deletion_ends(id, 100).unwrap();
        assert_eq!(
            database.deleted_at(id).unwrap(),
            None,
            "nothing was deleted"
        );
        database.deleted_from_card(files[0], 101).unwrap();
        database.deletion_ends(id, 102).unwrap();
        assert_eq!(database.deleted_at(id).unwrap(), Some(102));
        let stay: Vec<bool> = (database.card_import(id, None).unwrap().files.iter())
            .map(|f| f.stays)
            .collect();
        assert_eq!(stay, [true, true]);
    }
}
