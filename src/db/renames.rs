// SPDX-License-Identifier: GPL-3.0-or-later

//! What the database says of renaming files on disk (D62). A rename is
//! written down whole before its first file moves, so that after a crash it
//! is known which files are where they were not.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use rusqlite::{OptionalExtension, Row, Transaction, TransactionBehavior, params};

use super::{Database, DbError, stored};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RenameState {
    /// Under way, or broken off; being undone too.
    Running,
    Done,
    /// Done, and undone later.
    Undone,
    /// Not done: what had moved went back.
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RenamedState {
    Planned,
    Temp,
    Done,
    /// It has its old name again.
    Undone,
    /// It does not go back to its old name.
    Failed,
}

/// Between which of their names the files of a rename are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// The old and the new: no name in between is needed.
    Direct,
    /// The old and the one in between.
    Away,
    /// The one in between and the new.
    In,
}

const RENAME_STATES: [(RenameState, &str); 4] = [
    (RenameState::Running, "running"),
    (RenameState::Done, "done"),
    (RenameState::Undone, "undone"),
    (RenameState::Failed, "failed"),
];

const RENAMED_STATES: [(RenamedState, &str); 5] = [
    (RenamedState::Planned, "planned"),
    (RenamedState::Temp, "temp"),
    (RenamedState::Done, "done"),
    (RenamedState::Undone, "undone"),
    (RenamedState::Failed, "failed"),
];

const PHASES: [(Phase, i64); 3] = [(Phase::Direct, 0), (Phase::Away, 1), (Phase::In, 2)];

fn stored_as<T: Copy + PartialEq, S: Copy>(table: &[(T, S)], value: T) -> Option<S> {
    table.iter().find(|(v, _)| *v == value).map(|(_, s)| *s)
}

/// The value of column `at` of `row`, as `table` has it.
fn read_as<T: Copy, S: Copy + PartialEq<R>, R: rusqlite::types::FromSql>(
    table: &[(T, S)],
    row: &Row<'_>,
    at: usize,
) -> rusqlite::Result<T> {
    let text: R = row.get(at)?;
    let found = table.iter().find(|(_, s)| *s == text).map(|(v, _)| *v);
    found.ok_or(rusqlite::Error::IntegralValueOutOfRange(at, 0))
}

#[derive(Clone, Debug)]
pub struct NewRename<'a> {
    pub started_at: i64,
    /// The folder in which files are renamed, without links.
    pub root: &'a str,
    pub pattern: &'a str,
    pub two_phases: bool,
    /// The first number of the counter that is used, and the one after the
    /// last.
    pub numbers: Option<(u64, u64)>,
}

/// A file of a rename, with whole paths.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileOfRename {
    pub position: i64,
    /// The files of one number go together.
    pub kit: usize,
    pub old_path: String,
    /// Made when it is written down.
    pub temp_path: String,
    pub new_path: String,
    pub size: u64,
    pub mtime_ns: i64,
    pub inode: u64,
    pub state: RenamedState,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlannedRename {
    Written(i64),
    /// Another one is under way there.
    Busy,
    /// An import has used numbers since they were given here.
    NumbersGone,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rename {
    pub id: i64,
    pub root: String,
    pub pattern: String,
    pub phase: Phase,
    pub state: RenameState,
    /// All of it was done once: it is being undone, or was.
    pub was_done: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BegunUndo {
    Begun,
    /// It is not done, or is undone already.
    NotDone,
    /// A later rename has moved some of its files: that one goes first.
    Newer,
    /// Another one is under way there.
    Busy,
}

/// A rename under way has files in `root`, or above it.
fn is_busy(transaction: &Transaction<'_>, root: &str) -> Result<bool, DbError> {
    let mut query = transaction.prepare("SELECT root FROM renames WHERE state = 'running'")?;
    let mut rows = query.query([])?;
    while let Some(row) = rows.next()? {
        let other: String = row.get(0)?;
        let (other, root) = (Path::new(&other), Path::new(root));
        if other.starts_with(root) || root.starts_with(other) {
            return Ok(true);
        }
    }
    Ok(false)
}

impl Database {
    /// Writes down a rename and its files before any of them moves, with the
    /// numbers of the counter it uses (D35), in one transaction. Each file
    /// gets a name in between next to it.
    pub fn plan_rename(
        &mut self,
        rename: &NewRename<'_>,
        files: &[FileOfRename],
    ) -> Result<PlannedRename, DbError> {
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if is_busy(&transaction, rename.root)? {
            return Ok(PlannedRename::Busy);
        }
        if let Some((first, next)) = rename.numbers {
            let used = transaction.execute(
                "UPDATE counter SET next = ?2, given = max(given, ?2)
                 WHERE id = 1 AND next = ?1",
                params![stored(first)?, stored(next)?],
            )?;
            if used != 1 {
                return Ok(PlannedRename::NumbersGone);
            }
        }
        let phase = if rename.two_phases { 1 } else { 0 };
        transaction.execute(
            "INSERT INTO renames (started_at, root, pattern, phase, state)
             VALUES (?1, ?2, ?3, ?4, 'running')",
            params![rename.started_at, rename.root, rename.pattern, phase],
        )?;
        let id = transaction.last_insert_rowid();
        {
            let mut insert = transaction.prepare(
                "INSERT INTO renamed (rename_id, position, kit, old_path, temp_path, new_path,
                    size, mtime_ns, inode, state)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 'planned')",
            )?;
            for (position, file) in (0_i64..).zip(files) {
                let folder = Path::new(&file.old_path).parent().unwrap_or(Path::new("/"));
                let temp = folder.join(format!(".harvest-{id}-{position}"));
                insert.execute(params![
                    id,
                    position,
                    stored(file.kit as u64)?,
                    file.old_path,
                    temp.to_string_lossy(),
                    file.new_path,
                    stored(file.size)?,
                    file.mtime_ns,
                    file.inode.cast_signed(),
                ])?;
            }
        }
        transaction.commit()?;
        Ok(PlannedRename::Written(id))
    }

    pub fn rename(&self, id: i64) -> Result<Option<Rename>, DbError> {
        let found = self
            .connection
            .query_row(
                "SELECT id, root, pattern, phase, state, finished_at IS NOT NULL
                 FROM renames WHERE id = ?1",
                [id],
                |row| {
                    Ok(Rename {
                        id: row.get(0)?,
                        root: row.get(1)?,
                        pattern: row.get(2)?,
                        phase: read_as::<_, _, i64>(&PHASES, row, 3)?,
                        state: read_as::<_, _, String>(&RENAME_STATES, row, 4)?,
                        was_done: row.get(5)?,
                    })
                },
            )
            .optional()?;
        Ok(found)
    }

    /// The files of a rename, in the order they were to move.
    pub fn files_of_rename(&self, id: i64) -> Result<Vec<FileOfRename>, DbError> {
        let mut query = self.connection.prepare(
            "SELECT position, kit, old_path, temp_path, new_path, size, mtime_ns, inode, state
             FROM renamed WHERE rename_id = ?1 ORDER BY position",
        )?;
        let rows = query.query_map([id], |row| {
            Ok(FileOfRename {
                position: row.get(0)?,
                kit: usize::try_from(row.get::<_, i64>(1)?).unwrap_or_default(),
                old_path: row.get(2)?,
                temp_path: row.get(3)?,
                new_path: row.get(4)?,
                size: row.get::<_, i64>(5)?.cast_unsigned(),
                mtime_ns: row.get(6)?,
                inode: row.get::<_, i64>(7)?.cast_unsigned(),
                state: read_as::<_, _, String>(&RENAMED_STATES, row, 8)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The renames that are under way, or were when the program ended.
    pub fn running_renames(&self) -> Result<Vec<i64>, DbError> {
        let mut query = self
            .connection
            .prepare("SELECT id FROM renames WHERE state = 'running' ORDER BY id")?;
        let rows = query.query_map([], |row| row.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn set_renamed(
        &self,
        rename: i64,
        position: i64,
        state: RenamedState,
    ) -> Result<(), DbError> {
        self.connection.execute(
            "UPDATE renamed SET state = ?3 WHERE rename_id = ?1 AND position = ?2",
            params![rename, position, stored_as(&RENAMED_STATES, state)],
        )?;
        Ok(())
    }

    pub fn set_phase(&self, rename: i64, phase: Phase) -> Result<(), DbError> {
        self.connection.execute(
            "UPDATE renames SET phase = ?2 WHERE id = ?1",
            params![rename, stored_as(&PHASES, phase)],
        )?;
        Ok(())
    }

    /// The end of a rename, with where `files` have come to.
    pub fn finish_rename(
        &mut self,
        rename: i64,
        state: RenameState,
        now: i64,
        files: &[FileOfRename],
    ) -> Result<(), DbError> {
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        transaction.execute(
            "UPDATE renames SET state = ?2, finished_at = ?3 WHERE id = ?1",
            params![rename, stored_as(&RENAME_STATES, state), now],
        )?;
        {
            let mut update = transaction.prepare(
                "UPDATE renamed SET state = ?3, new_path = ?4
                 WHERE rename_id = ?1 AND position = ?2",
            )?;
            for file in files {
                let state = stored_as(&RENAMED_STATES, file.state);
                update.execute(params![rename, file.position, state, file.new_path])?;
            }
        }
        transaction.commit()?;
        Ok(())
    }

    /// A rename that is done is about to be undone, but for the files at the
    /// positions of `stay`.
    pub fn begin_undo(&mut self, rename: i64, stay: &[i64]) -> Result<BegunUndo, DbError> {
        let Some(found) = self.rename(rename)? else {
            return Ok(BegunUndo::NotDone);
        };
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if is_busy(&transaction, &found.root)? {
            return Ok(BegunUndo::Busy);
        }
        if has_newer(&transaction, rename)? {
            return Ok(BegunUndo::Newer);
        }
        let begun = transaction.execute(
            "UPDATE renames SET state = 'running' WHERE id = ?1 AND state = 'done'",
            [rename],
        )?;
        if begun != 1 {
            return Ok(BegunUndo::NotDone);
        }
        {
            let mut update = transaction.prepare(
                "UPDATE renamed SET state = 'failed' WHERE rename_id = ?1 AND position = ?2",
            )?;
            for position in stay {
                update.execute(params![rename, position])?;
            }
        }
        transaction.commit()?;
        Ok(BegunUndo::Begun)
    }
}

/// The copies of imports by where they are, with the name of the file on
/// its card and the session.
pub type Imported = HashMap<PathBuf, (String, Option<String>)>;

impl Database {
    /// The latest rename that is done and not undone: the one to undo.
    pub fn last_rename(&self) -> Result<Option<i64>, DbError> {
        Ok(self
            .connection
            .query_row(
                "SELECT id FROM renames WHERE state = 'done' ORDER BY id DESC LIMIT 1",
                [],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// The copies that imports verified, by where they are.
    pub fn imported_files(&self) -> Result<Imported, DbError> {
        let mut query = self.connection.prepare(
            "SELECT i.destination, f.target_path, f.source_path, f.session
             FROM files f JOIN imports i ON i.id = f.import_id
             WHERE f.state IN ('verified', 'uploaded', 'deleted_from_card')",
        )?;
        let rows = query.query_map([], |row| {
            let (destination, target, source): (String, String, String) =
                (row.get(0)?, row.get(1)?, row.get(2)?);
            let session: Option<String> = row.get(3)?;
            Ok((destination, target, source, session))
        })?;
        let mut imported = Imported::new();
        for row in rows {
            let (destination, target, source, session) = row?;
            let Some(name) = Path::new(&source).file_name() else {
                continue;
            };
            let name = name.to_string_lossy().into_owned();
            imported.insert(Path::new(&destination).join(target), (name, session));
        }
        Ok(imported)
    }
}

/// A later rename that is done, or being undone, has files of this one.
fn has_newer(transaction: &Transaction<'_>, rename: i64) -> Result<bool, DbError> {
    Ok(transaction.query_row(
        "SELECT EXISTS (
            SELECT 1 FROM renamed mine
            JOIN renamed later ON later.old_path = mine.new_path
                AND later.rename_id > mine.rename_id
            JOIN renames ON renames.id = later.rename_id
            WHERE mine.rename_id = ?1 AND renames.state IN ('running', 'done')
         )",
        [rename],
        |row| row.get(0),
    )?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TestDir;

    fn file(name: &str, size: u64) -> FileOfRename {
        FileOfRename {
            position: 0,
            kit: 3,
            old_path: format!("/p/{name}.JPG"),
            temp_path: String::new(),
            new_path: format!("/p/{name}-new.JPG"),
            size,
            mtime_ns: -5,
            inode: u64::MAX,
            state: RenamedState::Planned,
        }
    }

    #[test]
    fn a_rename_is_written_down_whole_or_not_at_all() {
        let dir = TestDir::new();
        let mut database = Database::open(&dir.path().join("harvest.sqlite3")).unwrap();
        let new = |numbers| NewRename {
            started_at: 7,
            root: "/p",
            pattern: "{name}",
            two_phases: true,
            numbers,
        };
        // A size that the database cannot hold, after a file that it can.
        let files = [file("a", 1), file("b", u64::MAX)];
        assert!(database.plan_rename(&new(Some((1, 3))), &files).is_err());
        assert!(database.running_renames().unwrap().is_empty());
        assert_eq!(database.next_number().unwrap(), 1);

        let files = [file("a", 1), file("b", 2)];
        let planned = database.plan_rename(&new(Some((1, 3))), &files).unwrap();
        let PlannedRename::Written(id) = planned else {
            panic!("{planned:?}")
        };
        assert_eq!(database.next_number().unwrap(), 3);
        let rename = database.rename(id).unwrap().unwrap();
        assert_eq!(
            (rename.root.as_str(), rename.pattern.as_str()),
            ("/p", "{name}")
        );
        assert_eq!(
            (rename.phase, rename.state),
            (Phase::Away, RenameState::Running)
        );
        assert!(!rename.was_done);
        let read = database.files_of_rename(id).unwrap();
        for (position, (read, file)) in read.iter().zip(&files).enumerate() {
            let expected = FileOfRename {
                position: position as i64,
                temp_path: format!("/p/.harvest-{id}-{position}"),
                ..file.clone()
            };
            assert_eq!(*read, expected);
        }
        // No other one above it, below it or there; one next to it.
        for (root, busy) in [
            ("/", true),
            ("/p", true),
            ("/p/sub", true),
            ("/pictures", false),
        ] {
            let planned = database
                .plan_rename(&NewRename { root, ..new(None) }, &[])
                .unwrap();
            assert_eq!(planned == PlannedRename::Busy, busy, "{root}");
        }
    }

    #[test]
    fn the_last_rename_is_the_latest_one_done() {
        let dir = TestDir::new();
        let mut database = Database::open(&dir.path().join("harvest.sqlite3")).unwrap();
        assert_eq!(database.last_rename().unwrap(), None);
        let new = NewRename {
            started_at: 1,
            root: "/p",
            pattern: "{name}",
            two_phases: false,
            numbers: None,
        };
        let mut ids = Vec::new();
        for _ in 0..3 {
            let PlannedRename::Written(id) = database.plan_rename(&new, &[]).unwrap() else {
                panic!("written")
            };
            database
                .finish_rename(id, RenameState::Done, 2, &[])
                .unwrap();
            ids.push(id);
        }
        assert_eq!(database.last_rename().unwrap(), Some(ids[2]));
        database
            .finish_rename(ids[2], RenameState::Undone, 3, &[])
            .unwrap();
        database
            .finish_rename(ids[1], RenameState::Failed, 3, &[])
            .unwrap();
        assert_eq!(database.last_rename().unwrap(), Some(ids[0]));
    }

    #[test]
    fn the_copies_of_imports_are_known_by_where_they_are() {
        let dir = TestDir::new();
        let mut database = Database::open(&dir.path().join("harvest.sqlite3")).unwrap();
        let import = super::super::tests::import();
        let files = vec![
            super::super::tests::file(0, "P1.JPG"),
            super::super::tests::file(1, "P2.JPG"),
        ];
        let id = database.plan_import(&import, 0, |_| files).unwrap();
        let rows = database.files(id).unwrap();
        let verified = super::super::tests::verified("2026/P1.JPG", "abc", false, None);
        database.mark_verified(rows[0].id, &verified).unwrap();
        let imported = database.imported_files().unwrap();
        let copy = Path::new(&import.destination).join("2026/P1.JPG");
        assert_eq!(imported.len(), 1, "only verified copies: {imported:?}");
        assert_eq!(imported.get(&copy), Some(&("P1.JPG".to_owned(), None)));
    }
}
