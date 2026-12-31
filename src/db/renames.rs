// SPDX-License-Identifier: GPL-3.0-or-later

//! What the database says of renaming files on disk (D62). A rename is
//! written down whole before its first file moves, so that after a crash it
//! is known which files are where they were not.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use rusqlite::{OptionalExtension, Row, Transaction, TransactionBehavior, params};

use super::{Database, DbError, stored};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RenameState {
    /// Under way, or broken off; being undone too.
    Running,
    Done,
    /// Done, and undone later.
    Undone,
    /// Not done: what had moved went back.
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RenamedState {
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
pub(crate) enum Phase {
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
pub(crate) struct NewRename<'a> {
    pub(crate) started_at: i64,
    /// The folder in which files are renamed, without links.
    pub(crate) root: &'a str,
    pub(crate) pattern: &'a str,
    pub(crate) two_phases: bool,
    /// The first number of the counter that is used, and the one after the
    /// last.
    pub(crate) numbers: Option<(u64, u64)>,
}

/// A file of a rename, with whole paths.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FileOfRename {
    pub(crate) position: i64,
    /// The files of one number go together.
    pub(crate) kit: usize,
    pub(crate) old_path: String,
    /// Made when it is written down.
    pub(crate) temp_path: String,
    pub(crate) new_path: String,
    pub(crate) size: u64,
    pub(crate) mtime_ns: i64,
    pub(crate) inode: u64,
    pub(crate) state: RenamedState,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PlannedRename {
    Written(i64),
    /// Another one is under way there.
    Busy,
    /// An import has used numbers since they were given here.
    NumbersGone,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Rename {
    pub(crate) root: String,
    pub(crate) phase: Phase,
    pub(crate) state: RenameState,
    /// All of it was done once: it is being undone, or was.
    pub(crate) was_done: bool,
}

/// A rename as the Log lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RenameListing {
    pub(crate) id: i64,
    pub(crate) started_at: i64,
    pub(crate) root: String,
    pub(crate) state: RenameState,
    pub(crate) files: u64,
    /// Of those, the ones that have their old names again.
    pub(crate) back: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BegunUndo {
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

/// The name in between of file `position` of rename `id`, next to it: the
/// rename gives it, and taking a rename back looks for it.
pub(crate) fn temp_name(id: i64, position: i64) -> String {
    format!(".harvest-{id}-{position}")
}

impl Database {
    /// Writes down a rename and its files before any of them moves, with the
    /// numbers of the counter it uses (D35), in one transaction. Each file
    /// gets a name in between next to it (tests and the tour).
    #[cfg(any(test, debug_assertions))]
    pub(crate) fn plan_rename(
        &mut self,
        rename: &NewRename<'_>,
        files: &[FileOfRename],
    ) -> Result<PlannedRename, DbError> {
        self.plan_rename_into(rename, files, &[])
    }

    /// The same with the folders that are to be made for the files, by
    /// their whole paths, the outer first.
    pub(crate) fn plan_rename_into(
        &mut self,
        rename: &NewRename<'_>,
        files: &[FileOfRename],
        folders: &[String],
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
        let phase = if rename.two_phases {
            Phase::Away
        } else {
            Phase::Direct
        };
        transaction.execute(
            "INSERT INTO renames (started_at, root, pattern, phase, state)
             VALUES (?1, ?2, ?3, ?4, 'running')",
            params![
                rename.started_at,
                rename.root,
                rename.pattern,
                stored_as(&PHASES, phase)
            ],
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
                let temp = folder.join(temp_name(id, position));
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
        {
            let mut insert = transaction.prepare(
                "INSERT OR IGNORE INTO renamed_folders (rename_id, path, made) VALUES (?1, ?2, 1)",
            )?;
            for folder in folders {
                insert.execute(params![id, folder])?;
            }
        }
        transaction.commit()?;
        Ok(PlannedRename::Written(id))
    }

    pub(crate) fn rename(&self, id: i64) -> Result<Option<Rename>, DbError> {
        let found = self
            .connection
            .query_row(
                "SELECT root, phase, state, finished_at IS NOT NULL
                 FROM renames WHERE id = ?1",
                [id],
                |row| {
                    Ok(Rename {
                        root: row.get(0)?,
                        phase: read_as::<_, _, i64>(&PHASES, row, 1)?,
                        state: read_as::<_, _, String>(&RENAME_STATES, row, 2)?,
                        was_done: row.get(3)?,
                    })
                },
            )
            .optional()?;
        Ok(found)
    }

    /// The files of a rename, in the order they were to move.
    pub(crate) fn files_of_rename(&self, id: i64) -> Result<Vec<FileOfRename>, DbError> {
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

    /// The folders of a rename by their whole paths: made by it, or
    /// removed by it once empty.
    pub(crate) fn folders_of_rename(&self, id: i64) -> Result<Vec<(String, bool)>, DbError> {
        let mut query = self
            .connection
            .prepare("SELECT path, made FROM renamed_folders WHERE rename_id = ?1 ORDER BY path")?;
        let rows = query.query_map([id], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// A folder that rename `id` removes now that it is empty.
    pub(crate) fn removing_folder(&self, id: i64, path: &str) -> Result<(), DbError> {
        self.connection.execute(
            "INSERT OR IGNORE INTO renamed_folders (rename_id, path, made) VALUES (?1, ?2, 0)",
            params![id, path],
        )?;
        Ok(())
    }

    /// The renames that are under way, or were when the program ended.
    pub(crate) fn running_renames(&self) -> Result<Vec<i64>, DbError> {
        let mut query = self
            .connection
            .prepare("SELECT id FROM renames WHERE state = 'running' ORDER BY id")?;
        let rows = query.query_map([], |row| row.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub(crate) fn set_renamed(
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

    pub(crate) fn set_phase(&self, rename: i64, phase: Phase) -> Result<(), DbError> {
        self.connection.execute(
            "UPDATE renames SET phase = ?2 WHERE id = ?1",
            params![rename, stored_as(&PHASES, phase)],
        )?;
        Ok(())
    }

    /// The end of a rename, with where `files` have come to. The photos on
    /// disk and the copies of imports go with the files in the same
    /// transaction (D63): to their new paths when it is done, back to their
    /// old ones when it is undone.
    pub(crate) fn finish_rename(
        &mut self,
        rename: i64,
        state: RenameState,
        now: i64,
        files: &[FileOfRename],
    ) -> Result<(), DbError> {
        let moves: Vec<(String, String)> = match state {
            RenameState::Done => (self.files_of_rename(rename)?.into_iter())
                .map(|file| (file.old_path, file.new_path))
                .collect(),
            RenameState::Undone => (files.iter())
                .filter(|file| file.state == RenamedState::Undone)
                .map(|file| (file.new_path.clone(), file.old_path.clone()))
                .collect(),
            RenameState::Running | RenameState::Failed => Vec::new(),
        };
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        transaction.execute(
            "UPDATE renames SET state = ?2, finished_at = ?3 WHERE id = ?1",
            params![rename, stored_as(&RENAME_STATES, state), now],
        )?;
        follow(&transaction, &moves)?;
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
    pub(crate) fn begin_undo(&mut self, rename: i64, stay: &[i64]) -> Result<BegunUndo, DbError> {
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
pub(super) type Imported = HashMap<PathBuf, (String, Option<String>)>;

impl Database {
    /// The renames that were done, the latest first; those that did not get
    /// through left every file as it was.
    pub(crate) fn renames(&self) -> Result<Vec<RenameListing>, DbError> {
        let mut query = self.connection.prepare(
            // The comments of gThumb that went with the files are not
            // counted, also in a rename written down before that.
            "SELECT r.id, r.started_at, r.root, r.state,
                coalesce(sum(f.old_path NOT LIKE '%/.comments/%'), 0),
                coalesce(sum(f.state = 'undone' AND f.old_path NOT LIKE '%/.comments/%'), 0)
             FROM renames r LEFT JOIN renamed f ON f.rename_id = r.id
             WHERE r.state IN ('done', 'undone')
             GROUP BY r.id ORDER BY r.started_at DESC, r.id DESC",
        )?;
        let rows = query.query_map([], |row| {
            Ok(RenameListing {
                id: row.get(0)?,
                started_at: row.get(1)?,
                root: row.get(2)?,
                state: read_as::<_, _, String>(&RENAME_STATES, row, 3)?,
                files: row.get::<_, i64>(4)?.cast_unsigned(),
                back: row.get::<_, i64>(5)?.cast_unsigned(),
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The latest rename that is done and not undone: the one to undo.
    pub(crate) fn last_rename(&self) -> Result<Option<i64>, DbError> {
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
    pub(crate) fn imported_files(&self) -> Result<Imported, DbError> {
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
        // A rename has the real paths of the files.
        let mut real: HashMap<String, PathBuf> = HashMap::new();
        for row in rows {
            let (destination, target, source, session) = row?;
            let Some(name) = Path::new(&source).file_name() else {
                continue;
            };
            let name = name.to_string_lossy().into_owned();
            let folder = (real.entry(destination))
                .or_insert_with_key(|destination| real_path(Path::new(destination)));
            // Out of the destination after a rename, with `..`.
            let at = lexical(&folder.join(target));
            imported.insert(at, (name, session));
        }
        Ok(imported)
    }
}

/// The photos on disk and the copies of imports at the first paths of
/// `moves` go to the second ones.
fn follow(transaction: &Transaction<'_>, moves: &[(String, String)]) -> Result<(), DbError> {
    if moves.is_empty() {
        return Ok(());
    }
    let moves = &as_chosen(transaction, moves)?;
    // All of them first, as files may swap their names.
    let mut taken = Vec::new();
    {
        let mut take =
            transaction.prepare("SELECT size, mtime_ns, key, sha1 FROM on_disk WHERE path = ?1")?;
        let mut delete = transaction.prepare("DELETE FROM on_disk WHERE path = ?1")?;
        for (from, to) in moves {
            let row = take
                .query_row([from], |row| {
                    let size: i64 = row.get(0)?;
                    let mtime: Option<i64> = row.get(1)?;
                    let key: Option<String> = row.get(2)?;
                    let sha1: Option<String> = row.get(3)?;
                    Ok((size, mtime, key, sha1))
                })
                .optional()?;
            if let Some(row) = row {
                delete.execute([from])?;
                taken.push((to, row));
            }
        }
        let mut insert = transaction.prepare(
            "INSERT OR REPLACE INTO on_disk (path, size, mtime_ns, key, sha1)
             VALUES (?1, ?2, ?3, ?4, ?5)",
        )?;
        for (to, (size, mtime, key, sha1)) in taken {
            insert.execute(params![to, size, mtime, key, sha1])?;
        }
    }
    let mut copies: HashMap<PathBuf, Vec<(i64, PathBuf)>> = HashMap::new();
    {
        let mut query = transaction.prepare(
            "SELECT f.id, i.destination, f.target_path
             FROM files f JOIN imports i ON i.id = f.import_id",
        )?;
        let rows = query.query_map([], |row| {
            let (id, destination, target): (i64, String, String) =
                (row.get(0)?, row.get(1)?, row.get(2)?);
            Ok((id, destination, target))
        })?;
        for row in rows {
            let (id, destination, target) = row?;
            let destination = PathBuf::from(destination);
            let at = lexical(&destination.join(target));
            copies.entry(at).or_default().push((id, destination));
        }
    }
    let mut update = transaction.prepare("UPDATE files SET target_path = ?2 WHERE id = ?1")?;
    for (from, to) in moves {
        for (id, destination) in copies.get(Path::new(from)).into_iter().flatten() {
            let target = relative(Path::new(to), destination);
            update.execute(params![id, target.to_string_lossy()])?;
        }
    }
    Ok(())
}

/// `moves`, which have the real paths of the files, with those in the folder
/// of an import that was chosen through a link put where the log of the
/// import and the photos on disk have them: under the folder as chosen.
fn as_chosen(
    transaction: &Transaction<'_>,
    moves: &[(String, String)],
) -> Result<Vec<(String, String)>, DbError> {
    let mut query = transaction.prepare("SELECT DISTINCT destination FROM imports")?;
    let chosen = query.query_map([], |row| row.get::<_, String>(0))?;
    let mut linked = Vec::new();
    for chosen in chosen {
        let chosen = PathBuf::from(chosen?);
        let real = real_path(&chosen);
        if real != chosen {
            linked.push((real, chosen));
        }
    }
    // The deepest first, of folders one in another.
    linked.sort_by_key(|(real, _)| std::cmp::Reverse(real.components().count()));
    let put = |path: &String| {
        (linked.iter())
            .find_map(|(real, chosen)| Some(chosen.join(Path::new(path).strip_prefix(real).ok()?)))
            .map_or_else(|| path.clone(), |path| path.to_string_lossy().into_owned())
    };
    Ok(moves
        .iter()
        .map(|(from, to)| (put(from), put(to)))
        .collect())
}

/// The path of `folder` without links, or as it reads when it is not there.
pub(crate) fn real_path(folder: &Path) -> PathBuf {
    folder.canonicalize().unwrap_or_else(|_| lexical(folder))
}

/// `path` without `.` and `..`, as they read.
pub(super) fn lexical(path: &Path) -> PathBuf {
    let mut clean = PathBuf::new();
    for part in path.components() {
        match part {
            std::path::Component::ParentDir => {
                clean.pop();
            }
            std::path::Component::CurDir => {}
            other => clean.push(other),
        }
    }
    clean
}

/// `path` from `base`, with `..` where it is not in it.
fn relative(path: &Path, base: &Path) -> PathBuf {
    let (path, base) = (lexical(path), lexical(base));
    let common = (path.components().zip(base.components()))
        .take_while(|(a, b)| a == b)
        .count();
    let mut relative = PathBuf::new();
    for _ in base.components().skip(common) {
        relative.push("..");
    }
    relative.extend(path.components().skip(common));
    relative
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
        assert_eq!(rename.root, "/p");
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
        // The Log has those done and undone, the latest first.
        let listed: Vec<(i64, RenameState)> = (database.renames().unwrap().iter())
            .map(|r| (r.id, r.state))
            .collect();
        assert_eq!(
            listed,
            [(ids[2], RenameState::Undone), (ids[0], RenameState::Done)]
        );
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

    /// A folder of an import chosen through a link: its copies are known by
    /// their real paths, those of a rename.
    #[test]
    fn the_copies_of_an_import_through_a_link_are_known_by_their_real_paths() {
        let dir = TestDir::new();
        let mut database = Database::open(&dir.path().join("harvest.sqlite3")).unwrap();
        let real = dir.path().join("disk/Obrazy");
        std::fs::create_dir_all(&real).unwrap();
        let link = dir.path().join("Obrazy");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let import = crate::db::NewImport {
            destination: link.to_string_lossy().into_owned(),
            ..super::super::tests::import()
        };
        let files = vec![super::super::tests::file(0, "P1.JPG")];
        let id = database.plan_import(&import, 0, |_| files).unwrap();
        let rows = database.files(id).unwrap();
        let verified = super::super::tests::verified("2026/P1.JPG", "abc", false, None);
        database.mark_verified(rows[0].id, &verified).unwrap();
        let imported = database.imported_files().unwrap();
        let copy = real.canonicalize().unwrap().join("2026/P1.JPG");
        assert_eq!(imported.get(&copy), Some(&("P1.JPG".to_owned(), None)));
    }

    /// The photos on disk and the copies of imports go with their files,
    /// also where two swap their names or one leaves the destination, and
    /// back with an undo; those that stay stay.
    #[test]
    fn the_paths_of_the_log_go_with_the_files() {
        use crate::db::DiskFile;
        let dir = TestDir::new();
        let mut database = Database::open(&dir.path().join("harvest.sqlite3")).unwrap();
        let import = super::super::tests::import();
        let names = ["a.JPG", "b.JPG", "c.JPG", "d.JPG"];
        let files = (0..)
            .zip(names)
            .map(|(n, name)| super::super::tests::file(n, name))
            .collect();
        let id = database.plan_import(&import, 0, |_| files).unwrap();
        let rows = database.files(id).unwrap();
        let destination = Path::new(&import.destination);
        let at = |name: &str| destination.join("2026").join(name);
        let mut on_disk = Vec::new();
        for (row, name) in rows.iter().zip(names) {
            let target = format!("2026/{name}");
            let verified = super::super::tests::verified(&target, name, false, None);
            database.mark_verified(row.id, &verified).unwrap();
            on_disk.push(DiskFile {
                path: at(name).to_string_lossy().into_owned(),
                size: 10,
                mtime_ns: Some(7),
                key: Some(format!("key of {name}")),
                sha1: Some(format!("sum of {name}")),
            });
        }
        database.put_on_disk(&on_disk).unwrap();
        let away = destination.parent().unwrap().join("elsewhere/x.JPG");
        let moved = [
            (at("a.JPG"), at("b.JPG")),
            (at("b.JPG"), at("a.JPG")),
            (at("c.JPG"), away.clone()),
        ];
        let rename_files: Vec<FileOfRename> = (0..)
            .zip(&moved)
            .map(|(position, (old, new))| FileOfRename {
                position,
                kit: position as usize,
                old_path: old.to_string_lossy().into_owned(),
                temp_path: String::new(),
                new_path: new.to_string_lossy().into_owned(),
                size: 10,
                mtime_ns: 7,
                inode: 1,
                state: RenamedState::Planned,
            })
            .collect();
        let new = NewRename {
            started_at: 1,
            root: "/home/u",
            pattern: "{name}",
            two_phases: true,
            numbers: None,
        };
        let PlannedRename::Written(rename) = database.plan_rename(&new, &rename_files).unwrap()
        else {
            panic!("written")
        };
        let state = |database: &Database| {
            let targets: Vec<String> = database
                .files(id)
                .unwrap()
                .into_iter()
                .map(|f| f.target_path)
                .collect();
            let mut on_disk: Vec<(String, Option<String>)> = (database.photos_on_disk().unwrap())
                .into_iter()
                .map(|f| (f.path, f.key))
                .collect();
            on_disk.sort();
            (targets, on_disk)
        };
        let before = state(&database);
        // Broken off: nothing goes.
        database
            .finish_rename(rename, RenameState::Failed, 2, &[])
            .unwrap();
        assert_eq!(state(&database), before);
        database
            .connection
            .execute(
                "UPDATE renames SET state = 'running', finished_at = NULL",
                [],
            )
            .unwrap();
        database
            .finish_rename(rename, RenameState::Done, 2, &[])
            .unwrap();
        let (targets, on_disk) = state(&database);
        assert_eq!(
            targets,
            [
                "2026/b.JPG",
                "2026/a.JPG",
                "../elsewhere/x.JPG",
                "2026/d.JPG"
            ]
        );
        let key_at = |path: &Path| {
            let path = path.to_string_lossy();
            on_disk
                .iter()
                .find(|(p, _)| *p == path)
                .and_then(|(_, s)| s.clone())
        };
        assert_eq!(key_at(&at("b.JPG")).as_deref(), Some("key of a.JPG"));
        assert_eq!(key_at(&at("a.JPG")).as_deref(), Some("key of b.JPG"));
        assert_eq!(key_at(&away).as_deref(), Some("key of c.JPG"));
        assert_eq!(key_at(&at("c.JPG")), None);
        let imported = database.imported_files().unwrap();
        assert_eq!(
            imported.get(&lexical(&away)).map(|(name, _)| name.as_str()),
            Some("c.JPG")
        );
        // Undone but for the photo that went away.
        assert_eq!(database.begin_undo(rename, &[2]).unwrap(), BegunUndo::Begun);
        let mut back = database.files_of_rename(rename).unwrap();
        for file in &mut back[..2] {
            file.state = RenamedState::Undone;
        }
        database
            .finish_rename(rename, RenameState::Undone, 3, &back)
            .unwrap();
        let (targets, _) = state(&database);
        assert_eq!(
            targets,
            [
                "2026/a.JPG",
                "2026/b.JPG",
                "../elsewhere/x.JPG",
                "2026/d.JPG"
            ]
        );
    }

    #[test]
    fn a_path_from_another_has_its_way_up() {
        let relative = |a: &str, b: &str| relative(Path::new(a), Path::new(b));
        assert_eq!(relative("/p/a/b.JPG", "/p"), Path::new("a/b.JPG"));
        assert_eq!(relative("/q/b.JPG", "/p/x"), Path::new("../../q/b.JPG"));
        assert_eq!(relative("/p/../q/./b.JPG", "/p/"), Path::new("../q/b.JPG"));
        assert_eq!(
            lexical(Path::new("/p/2026/../x.JPG")),
            Path::new("/p/x.JPG")
        );
    }
}
