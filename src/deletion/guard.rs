// SPDX-License-Identifier: GPL-3.0-or-later

//! Where a file may be deleted at all. A build for tests or for debugging
//! deletes only in `~/.cache/harvest/`, on the loop device of an image that
//! is there, on a file system in memory, and in the folder of a test of the
//! same process: no test and no mistake takes anything off a real card.
//! Only `build-aux/proba-usuwania.sh`, which the author runs, lets a debug
//! build delete from one.

use std::ffi::OsStr;
use std::fs::{self, File};
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use gtk::glib;

use crate::copy;

/// `f_type` of ramfs, from `linux/magic.h`.
const RAMFS_MAGIC: i64 = 0x8584_58f6;
/// Set to 1, it lets a debug build delete from a real card.
const REAL_CARD: &str = "HARVEST_DEBUG_REAL_CARD";

/// Refuses `folder`, opened at `root`, where this build must not delete.
pub fn check(root: &Path, folder: &File) -> io::Result<()> {
    if !cfg!(any(test, debug_assertions)) {
        return Ok(());
    }
    let cache = glib::user_cache_dir().join("harvest");
    if is_under(&cache, root, folder)?
        || is_image_under(&cache, folder)?
        || is_of_this_test(root, folder)?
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

/// `root` is in `base`, by its real path and on the same file system:
/// nothing else is mounted there.
fn is_under(base: &Path, root: &Path, folder: &File) -> io::Result<bool> {
    let Ok(base) = base.canonicalize() else {
        return Ok(false);
    };
    let real = root.canonicalize()?;
    let (opened, at_path) = (folder.metadata()?, fs::symlink_metadata(&real)?);
    Ok(real.starts_with(&base)
        && (opened.dev(), opened.ino()) == (at_path.dev(), at_path.ino())
        && opened.dev() == fs::metadata(&base)?.dev())
}

/// The file system of `folder` is on a loop device whose image is in `base`.
fn is_image_under(base: &Path, folder: &File) -> io::Result<bool> {
    let device = folder.metadata()?.dev();
    let backing = format!(
        "/sys/dev/block/{}:{}/loop/backing_file",
        libc::major(device),
        libc::minor(device)
    );
    let Ok(image) = fs::read_to_string(backing) else {
        return Ok(false);
    };
    let real = |path: &Path| path.canonicalize().ok();
    Ok(match (real(Path::new(image.trim_end())), real(base)) {
        (Some(image), Some(base)) => image.starts_with(base),
        _ => false,
    })
}

/// `root` is in a folder of `testutil::TestDir` of this process.
fn is_of_this_test(root: &Path, folder: &File) -> io::Result<bool> {
    let base = std::env::temp_dir();
    let (Ok(base), Ok(real)) = (base.canonicalize(), root.canonicalize()) else {
        return Ok(false);
    };
    let Some(first) = real
        .strip_prefix(&base)
        .ok()
        .and_then(|inside| inside.components().next())
    else {
        return Ok(false);
    };
    let first = first.as_os_str().to_string_lossy();
    if !cfg!(test) || !first.starts_with(&format!("harvest-test-{}-", std::process::id())) {
        return Ok(false);
    }
    is_under(&base.join(PathBuf::from(&*first)), root, folder)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TestDir;

    fn under(base: &Path, root: &Path) -> bool {
        is_under(base, root, &File::open(root).unwrap()).unwrap()
    }

    #[test]
    fn a_folder_is_under_another_by_its_real_path() {
        let dir = TestDir::new();
        dir.write("cache/card/DCIM/P1.JPG", b"photo");
        dir.write("cache-of-another/card/P1.JPG", b"photo");
        let base = dir.path().join("cache");
        assert!(under(&base, &base));
        assert!(under(&base, &base.join("card/DCIM")));
        assert!(!under(&base, dir.path()));
        assert!(!under(&base, &dir.path().join("cache-of-another/card")));
        assert!(!under(&base, &base.join("../cache-of-another/card")));
        let link = base.join("link");
        std::os::unix::fs::symlink(dir.path().join("cache-of-another"), &link).unwrap();
        assert!(!under(&base, &link));
        assert!(!under(&dir.path().join("missing"), &base));
    }

    /// A card mounted in the cache is not of the cache.
    #[test]
    fn what_is_mounted_in_a_folder_is_not_under_it() {
        assert!(under(Path::new("/"), Path::new("/")));
        assert!(!under(Path::new("/"), Path::new("/proc")));
    }

    /// The folder that was opened is the one that is checked.
    #[test]
    fn another_folder_put_in_its_place_is_not_the_one_opened() {
        let dir = TestDir::new();
        dir.write("card/P1.JPG", b"photo");
        let card = dir.path().join("card");
        let opened = File::open(&card).unwrap();
        fs::rename(&card, dir.path().join("away")).unwrap();
        fs::create_dir(&card).unwrap();
        assert!(!is_under(dir.path(), &card, &opened).unwrap());
    }

    #[test]
    fn a_folder_on_a_disk_is_not_on_an_image() {
        let dir = TestDir::new();
        let opened = File::open(dir.path()).unwrap();
        assert!(!is_image_under(dir.path(), &opened).unwrap());
    }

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
