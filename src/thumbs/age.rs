// SPDX-License-Identifier: GPL-3.0-or-later

//! How long the thumbnails stay in the disk cache: 30 days after they were
//! last used. A thumbnail taken from the cache counts as used: the time of
//! its file is set to now, at most once a day, so that a card shown every
//! day writes nothing more. At start, a thread removes the files of the
//! cache that nobody used for 30 days: thumbnails, the markers of failed
//! attempts, and the folders that end up empty.

use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, SystemTime};

/// How long a thumbnail nobody uses stays in the cache.
const UNUSED: Duration = Duration::from_secs(30 * 24 * 60 * 60);
/// How long a use of a thumbnail is not written again.
const USE_KEPT: Duration = Duration::from_secs(24 * 60 * 60);

/// `path` was taken from the cache at `now`: its time becomes `now`,
/// unless it was set less than a day before.
pub(super) fn mark_used(path: &Path, now: SystemTime) -> io::Result<()> {
    let modified = fs::metadata(path)?.modified()?;
    if now.duration_since(modified).is_ok_and(|age| age < USE_KEPT) {
        return Ok(());
    }
    File::open(path)?.set_modified(now)
}

/// Removes the files under `root` not used since 30 days before `now`, and
/// the folders left empty; `root` stays. Returns how many files went.
pub(super) fn remove_unused(root: &Path, now: SystemTime) -> io::Result<usize> {
    let Some(limit) = now.checked_sub(UNUSED) else {
        return Ok(0);
    };
    let mut removed = 0;
    let mut folders: Vec<PathBuf> = Vec::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(folder) = pending.pop() {
        for entry in fs::read_dir(&folder)? {
            let entry = entry?;
            let kind = entry.file_type()?;
            if kind.is_dir() {
                pending.push(entry.path());
                folders.push(entry.path());
            } else if kind.is_file() && entry.metadata()?.modified()? < limit {
                fs::remove_file(entry.path())?;
                removed += 1;
            }
        }
    }
    // The deepest first; a folder with files left stays.
    folders.sort_by_key(|f| std::cmp::Reverse(f.components().count()));
    for folder in folders {
        let _ = fs::remove_dir(folder);
    }
    Ok(removed)
}

/// Runs `remove_unused` on `root` in a thread of its own, now.
pub(crate) fn remove_unused_in_background(root: &Path) {
    let root = root.to_path_buf();
    let spawned = thread::Builder::new()
        .name("thumbnail-cache".into())
        .spawn(move || match remove_unused(&root, SystemTime::now()) {
            Ok(0) => {}
            Ok(n) => eprintln!("harvest: {n} thumbnails unused for 30 days removed"),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => eprintln!("harvest: cannot clean {}: {e}", root.display()),
        });
    if let Err(e) = spawned {
        eprintln!("harvest: cannot start the cleaning of the thumbnails: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TestDir;

    const DAY: Duration = Duration::from_secs(24 * 60 * 60);

    fn aged(dir: &TestDir, name: &str, age: Duration, now: SystemTime) -> PathBuf {
        let path = dir.write(name, b"thumbnail");
        File::open(&path).unwrap().set_modified(now - age).unwrap();
        path
    }

    fn modified(path: &Path) -> SystemTime {
        fs::metadata(path).unwrap().modified().unwrap()
    }

    #[test]
    fn a_use_is_written_at_most_once_a_day() {
        let dir = TestDir::new();
        let now = SystemTime::now();
        let old = aged(&dir, "old.jpg", 2 * DAY, now);
        let recent = aged(&dir, "recent.jpg", DAY / 2, now);
        mark_used(&old, now).unwrap();
        mark_used(&recent, now).unwrap();
        assert_eq!(modified(&old), now);
        assert_eq!(modified(&recent), now - DAY / 2);
    }

    #[test]
    fn thumbnails_unused_for_30_days_go_with_their_empty_folders() {
        let dir = TestDir::new();
        let now = SystemTime::now();
        let gone = aged(&dir, "512-v1/ab/gone.jpg", 31 * DAY, now);
        let failed = aged(&dir, "512-v1/ab/failed.fail", 40 * DAY, now);
        let kept = aged(&dir, "512-v1/cd/kept.jpg", 29 * DAY, now);
        assert_eq!(remove_unused(dir.path(), now).unwrap(), 2);
        assert!(!gone.exists() && !failed.exists());
        assert!(kept.exists());
        assert!(!dir.path().join("512-v1/ab").exists());
        assert!(dir.path().join("512-v1/cd").exists());
        // Nothing to remove: nothing goes.
        assert_eq!(remove_unused(dir.path(), now).unwrap(), 0);
        assert!(dir.path().exists());
    }
}
