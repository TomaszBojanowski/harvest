// SPDX-License-Identifier: GPL-3.0-or-later

//! Where a file may be deleted at all. A build for tests or for debugging
//! deletes only where [`guard`] lets it and on a file system in memory: no
//! test and no mistake takes anything off a real card. Only
//! `build-aux/proba-usuwania.sh`, which the author runs, lets a debug build
//! delete from one.

use std::ffi::OsStr;
use std::fs::File;
use std::io;
use std::path::Path;

use crate::copy;
use crate::guard;

/// `f_type` of ramfs, from `linux/magic.h`.
const RAMFS_MAGIC: i64 = 0x8584_58f6;
/// Set to 1, it lets a debug build delete from a real card.
const REAL_CARD: &str = "HARVEST_DEBUG_REAL_CARD";

/// Refuses `folder`, opened at `root`, where this build must not delete.
pub(super) fn check(root: &Path, folder: &File) -> io::Result<()> {
    if !cfg!(any(test, debug_assertions)) {
        return Ok(());
    }
    if guard::is_for_tests(root, folder)?
        // The card of the tour of the window; no card is one.
        || is_in_memory(folder)?
        || lets_real_card(std::env::var_os(REAL_CARD).as_deref(), cfg!(test))
    {
        return Ok(());
    }
    Err(io::Error::new(
        io::ErrorKind::PermissionDenied,
        "a debug build deletes only in ~/.cache/harvest and in the folders of its tests",
    ))
}

fn is_in_memory(folder: &File) -> io::Result<bool> {
    Ok(copy::file_system_type(folder)? == RAMFS_MAGIC)
}

/// The author asked for a real card, and it is the app, not a test.
fn lets_real_card(asked: Option<&OsStr>, test: bool) -> bool {
    !test && asked == Some(OsStr::new("1"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TestDir;

    /// The tour, whose card is in memory, sees one that is.
    #[test]
    fn a_folder_on_a_disk_is_not_in_memory() {
        let dir = TestDir::new();
        for path in [
            dir.path(),
            Path::new("/"),
            Path::new("/proc"),
            Path::new("/dev/shm"),
        ] {
            let Ok(opened) = File::open(path) else {
                continue;
            };
            assert!(!is_in_memory(&opened).unwrap(), "{}", path.display());
        }
    }

    #[test]
    fn no_test_is_let_onto_a_real_card() {
        let asked = |value| lets_real_card(Some(OsStr::new(value)), false);
        assert!(asked("1"));
        assert!(!asked("0") && !asked("") && !asked("yes") && !asked("11"));
        assert!(!lets_real_card(None, false));
        assert!(!lets_real_card(Some(OsStr::new("1")), true));
    }
}
