// SPDX-License-Identifier: GPL-3.0-or-later

//! Where a build for tests or for debugging may delete or rename files: in
//! `~/.cache/harvest/`, also given by the document portal to a sandbox, on
//! the loop device of an image that is there, and in the folder of a test of
//! the same process. No test and no mistake touches the photos or a card of
//! the person.

use std::fs::{self, File};
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};

use gtk::glib;

use crate::portal;

/// `folder`, opened at `root`, is such a place.
pub(crate) fn is_for_tests(root: &Path, folder: &File) -> io::Result<bool> {
    let cache = glib::user_cache_dir().join("harvest");
    let given = glib::home_dir().join(".cache/harvest");
    Ok(is_under(&cache, root, folder)?
        || is_given_under(&given, &portal::host_path(root), root)
        || is_image_under(&cache, folder)?
        || is_of_this_test(root, folder)?)
}

/// `root` is a folder of the document portal, which says it is `host` on
/// the computer, in `base`. A sandbox has `~/.cache/harvest/` of the person
/// only through the portal; a folder the portal forgot has a name alone.
fn is_given_under(base: &Path, host: &Path, root: &Path) -> bool {
    host != root
        && host.is_absolute()
        && !host.components().any(|c| c == Component::ParentDir)
        && host.starts_with(base)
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
    fn a_folder_of_the_portal_is_by_the_path_it_says() {
        let base = Path::new("/home/ala/.cache/harvest");
        let given = |host: &str| {
            is_given_under(
                base,
                Path::new(host),
                Path::new("/run/flatpak/doc/ab12/proba"),
            )
        };
        assert!(given("/home/ala/.cache/harvest/proba"));
        assert!(!given("/home/ala/Obrazy/proba"));
        assert!(!given("/home/ala/.cache/harvest/../../Obrazy"));
        assert!(!given("/home/ala/.cache/harvest-other/proba"));
        assert!(!given("proba"));
        // A path that is not of the portal goes by its own place.
        let cache = Path::new("/home/ala/.cache/harvest/proba");
        assert!(!is_given_under(base, cache, cache));
    }

    #[test]
    fn a_folder_on_a_disk_is_not_on_an_image() {
        let dir = TestDir::new();
        let opened = File::open(dir.path()).unwrap();
        assert!(!is_image_under(dir.path(), &opened).unwrap());
    }
}
