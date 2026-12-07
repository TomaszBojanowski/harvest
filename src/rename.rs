// SPDX-License-Identifier: GPL-3.0-or-later

//! Renaming files on the disk (PLAN.md 4.11, D60–D62). The contents are never
//! touched and nothing is overwritten; everything is done below an open
//! folder, which [`Place`] opens only where a build may rename.

pub(crate) mod look;
pub(crate) mod plan;
pub(crate) mod replace;
pub(crate) mod run;
#[cfg(test)]
mod tests;

use std::ffi::OsStr;
use std::fs::File;
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Component, Path, PathBuf};

use crate::at::{self, Stat};
use crate::copy;
use crate::guard;

/// Why files are not renamed in a folder.
#[derive(Debug)]
pub(crate) enum CannotOpen {
    /// It is the card of a camera, or a folder of one: no file of a card is
    /// changed.
    Card,
    Io(io::Error),
}

impl From<io::Error> for CannotOpen {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

/// The folder below which files are renamed. Nothing is renamed but through
/// it.
#[derive(Debug)]
pub(crate) struct Place {
    folder: File,
    /// Without links.
    path: PathBuf,
    /// The file system of it all: no other one is entered.
    device: u64,
}

impl Place {
    /// Where it is, without links.
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    /// Opens the folder at `path`, which is no link. A build for tests or
    /// for debugging renames only where [`guard`] lets it.
    pub(crate) fn open(path: &Path) -> Result<Self, CannotOpen> {
        let folder = File::options()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(path)?;
        if cfg!(any(test, debug_assertions)) && !guard::is_for_tests(path, &folder)? {
            return Err(CannotOpen::Io(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "a debug build renames only in ~/.cache/harvest and in the folders of its tests",
            )));
        }
        let device = folder.metadata()?.dev();
        let path = path.canonicalize()?;
        if is_card(medium(&path, device)) {
            return Err(CannotOpen::Card);
        }
        Ok(Self {
            folder,
            path,
            device,
        })
    }

    /// The folder at `relative` in it, by no link and on the same file
    /// system.
    pub(crate) fn folder(&self, relative: &Path) -> io::Result<Folder> {
        let astray = || io::Error::from_raw_os_error(libc::ENOTDIR);
        let mut folder = self.folder.try_clone()?;
        for part in relative.components() {
            let Component::Normal(name) = part else {
                return Err(astray());
            };
            folder = at::open_folder(&folder, name)?;
            if folder.metadata()?.dev() != self.device {
                return Err(astray());
            }
        }
        let resolution = copy::time_resolution_ns(&folder);
        Ok(Folder { folder, resolution })
    }
}

/// The folder nearest to `/` of those that hold `path` on its file system.
fn medium(path: &Path, device: u64) -> &Path {
    path.ancestors()
        .take_while(|above| {
            std::fs::symlink_metadata(above).is_ok_and(|found| found.dev() == device)
        })
        .last()
        .unwrap_or(path)
}

/// The medium at `root` is the card of a camera.
fn is_card(root: &Path) -> bool {
    root.join("DCIM").is_dir()
}

/// An open folder of a [`Place`].
pub(crate) struct Folder {
    folder: File,
    /// How closely its file system keeps a time, in nanoseconds.
    resolution: i64,
}

impl Folder {
    /// The path to `name` in the folder that is open, wherever it is now.
    fn path(&self, name: &str) -> PathBuf {
        PathBuf::from(format!("/proc/self/fd/{}", self.folder.as_raw_fd())).join(name)
    }

    /// What `name` is, a link as itself; none when there is nothing.
    pub(crate) fn stat(&self, name: &str) -> io::Result<Option<Stat>> {
        match at::stat(&self.folder, OsStr::new(name)) {
            Ok(found) => Ok(Some(found)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// The numbers of its files last: they tell a file from another one
    /// after a restart too. FAT and exFAT, and what is not known, have none.
    fn has_lasting_numbers(&self) -> bool {
        self.resolution == 1
    }

    /// Its file system takes `a` and `A` for one name, told from the files
    /// `names` that are there: nothing is written.
    pub(crate) fn ignores_case(&self, names: &[String]) -> io::Result<bool> {
        for name in names {
            let other = other_letters(name);
            if other == *name || names.contains(&other) {
                continue;
            }
            let Some(file) = self.stat(name)? else {
                continue;
            };
            let same = |found: Stat| (found.device, found.inode) == (file.device, file.inode);
            return Ok(self.stat(&other)?.is_some_and(same));
        }
        Ok(false)
    }
}

/// `name` with its letters the other way.
fn other_letters(name: &str) -> String {
    let other = |c: char| match c {
        'a'..='z' => c.to_ascii_uppercase(),
        'A'..='Z' => c.to_ascii_lowercase(),
        c => c,
    };
    name.chars().map(other).collect()
}
