// SPDX-License-Identifier: GPL-3.0-or-later

//! Deleting the files of an import from its card (PLAN.md 4.8, D56, D57):
//! the one thing Harvest does that cannot be undone.

pub mod gate;
mod guard;

use std::fs::File;
use std::io;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

/// The root of a card from which files may be deleted. Nothing is deleted
/// but through it, and it is opened only where [`guard`] lets it.
pub struct Root {
    folder: File,
    path: PathBuf,
}

impl Root {
    pub fn open(path: &Path) -> io::Result<Self> {
        let folder = File::options()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(path)?;
        guard::check(path, &folder)?;
        Ok(Self {
            folder,
            path: path.to_owned(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TestDir;

    /// A folder next to those of the tests, removed when dropped.
    struct Elsewhere(PathBuf);

    impl Elsewhere {
        fn new() -> Self {
            let name = format!("harvest-elsewhere-{}", std::process::id());
            let path = std::env::temp_dir().join(name);
            std::fs::create_dir_all(path.join("DCIM")).unwrap();
            std::fs::write(path.join("DCIM/P1.JPG"), b"photo").unwrap();
            Self(path)
        }
    }

    impl Drop for Elsewhere {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// A real card is out of reach of a test and of a debug build, by any
    /// path to it.
    #[test]
    fn nothing_is_deleted_outside_of_the_cache_and_of_the_tests() {
        let elsewhere = Elsewhere::new();
        let dir = TestDir::new();
        let link = dir.path().join("card");
        std::os::unix::fs::symlink(&elsewhere.0, &link).unwrap();
        let inside = dir.path().join("card/DCIM");
        let back = dir.path().join("..").join(elsewhere.0.file_name().unwrap());
        let mut roots = vec![
            elsewhere.0.clone(),
            elsewhere.0.join("DCIM"),
            inside,
            back,
            PathBuf::from("/"),
            PathBuf::from("/run"),
            std::env::temp_dir(),
            gtk::glib::home_dir(),
        ];
        roots.push(gtk::glib::home_dir().join(".cache"));
        for root in roots {
            let refused = Root::open(&root).err().map(|e| e.kind());
            // A folder that this computer does not have is refused too.
            let kinds = [io::ErrorKind::PermissionDenied, io::ErrorKind::NotFound];
            assert!(
                refused.is_some_and(|kind| kinds.contains(&kind)),
                "{} can be deleted from: {refused:?}",
                root.display()
            );
        }
        // Not even the link itself.
        assert!(Root::open(&link).is_err());
        assert!(elsewhere.0.join("DCIM/P1.JPG").exists());
    }

    #[test]
    fn a_card_of_a_test_can_be_deleted_from() {
        let dir = TestDir::new();
        dir.write("card/DCIM/P1.JPG", b"photo");
        assert!(Root::open(&dir.path().join("card")).is_ok());
        let root = Root::open(dir.path()).unwrap();
        assert_eq!(root.path, dir.path());
        assert!(root.folder.metadata().unwrap().is_dir());
    }

    /// An image of `~/.cache/harvest/` is one, wherever it is mounted.
    #[test]
    #[ignore = "needs the image of a card: build-aux/na-obrazach.sh"]
    fn the_image_of_a_card_can_be_deleted_from_on_an_image() {
        let card = PathBuf::from(std::env::var("HARVEST_TEST_CARD").unwrap());
        assert!(!card.starts_with(gtk::glib::user_cache_dir()));
        assert!(Root::open(&card).is_ok());
    }
}
