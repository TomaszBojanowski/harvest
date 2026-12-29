// SPDX-License-Identifier: GPL-3.0-or-later

//! What the card of the gate shows of an import (docs/makiety/README.md,
//! 09): its gate, and what the question before a deletion tells. Read from
//! the database, the copies and the card; nothing is changed.

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use super::gate::{COPY_CHANGED, Gate};
use super::{OpenCard, gate_of, stays};
use crate::db::{CardFile, CardImport, Database, DbError, FileState, file_name};
use crate::scan::{Kind, kind_of};
use crate::shots::is_jpeg_name;
use crate::source_file;

/// What is known of the gate of an import.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Look {
    pub(crate) import: i64,
    pub(crate) gate: Gate,
    /// All the files of the import, and those deleted from the card.
    pub(crate) files: usize,
    pub(crate) deleted: usize,
    /// The name of a copy that has another sum than that of the import.
    pub(crate) changed: Option<String>,
    /// The RAW files of pairs that stay, as only their JPEGs were imported.
    pub(crate) raw_left: usize,
    /// The files to delete that are not on the server of the settings, when
    /// there is one.
    pub(crate) not_uploaded: usize,
    /// When the files were deleted, all but those that stay.
    pub(crate) deleted_at: Option<i64>,
}

/// Looks at `import`, whose card is at `card` when it is in the reader; none
/// for an import from a folder, which has no gate (D56), and for one
/// without files.
pub(crate) fn look(
    database: &Database,
    import: i64,
    card: Option<&Path>,
    after_upload: bool,
    server: Option<&str>,
) -> Result<Option<Look>, DbError> {
    let found = database.card_import(import, server)?;
    // One that cannot be opened is away by now.
    let card = card.and_then(|path| OpenCard::open(path).ok());
    let Some(gate) = gate_of(&found, card.as_ref(), after_upload) else {
        return Ok(None);
    };
    if found.files.is_empty() {
        return Ok(None);
    }
    let to_delete = |f: &&CardFile| f.state.is_left() && !stays(f, card.as_ref());
    let changed = |f: &&CardFile| f.issue.as_deref() == Some(COPY_CHANGED);
    Ok(Some(Look {
        import,
        files: found.files.len(),
        deleted: (found.files.iter())
            .filter(|f| f.state == FileState::DeletedFromCard)
            .count(),
        changed: (found.files.iter().find(changed))
            .map(|f| file_name(&f.copy.to_string_lossy()).to_owned()),
        raw_left: card.as_ref().map_or(0, |card| raw_left(&found, card)),
        not_uploaded: match server {
            Some(_) => (found.files.iter())
                .filter(to_delete)
                .filter(|f| !f.uploaded)
                .count(),
            None => 0,
        },
        deleted_at: database.deleted_at(import)?,
        gate,
    }))
}

/// The RAW files on the card next to a JPEG of the import of the same name,
/// that are not of the import (D57, D65).
fn raw_left(import: &CardImport, card: &OpenCard) -> usize {
    let imported: HashSet<&str> = (import.files.iter())
        .map(|f| f.source_path.as_str())
        .collect();
    let mut raws: HashMap<PathBuf, HashSet<OsString>> = HashMap::new();
    (import.files.iter())
        .filter(|f| f.state.is_left() && is_jpeg_name(Path::new(&f.source_path)))
        .filter(|f| {
            let path = Path::new(&f.source_path);
            let (Some(folder), Some(stem)) = (path.parent(), path.file_stem()) else {
                return false;
            };
            raws.entry(folder.to_owned())
                .or_insert_with(|| raws_in(card, folder, &imported))
                .contains(&stem.to_ascii_lowercase())
        })
        .count()
}

/// The names, without the extension and in lower case, of the RAW files in
/// `folder` of the card that are not `imported`.
fn raws_in(card: &OpenCard, folder: &Path, imported: &HashSet<&str>) -> HashSet<OsString> {
    let Ok(entries) = source_file::read_dir(&card.real.join(folder)) else {
        return HashSet::new();
    };
    (entries.filter_map(Result::ok))
        .filter(|e| !e.is_dir && kind_of(&e.path) == Some(Kind::Raw))
        .filter(|e| {
            let path = folder.join(&e.name);
            !path.to_str().is_some_and(|p| imported.contains(p))
        })
        .filter_map(|e| Some(Path::new(&e.name).file_stem()?.to_ascii_lowercase()))
        .collect()
}
