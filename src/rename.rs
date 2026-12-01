// SPDX-License-Identifier: GPL-3.0-or-later

//! Renaming files on the disk (PLAN.md 4.11, D60–D62). The contents are never
//! touched and nothing is overwritten; everything is done below an open
//! folder, which [`Place`] opens only where a build may rename.

pub mod plan;
pub mod replace;
#[cfg(test)]
mod tests;

use std::fs::File;
use std::io;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use crate::guard;

/// The folder below which files are renamed. Nothing is renamed but through
/// it.
pub struct Place {
    folder: File,
    path: PathBuf,
    /// The file system of it all: no other one is entered.
    device: u64,
}

impl Place {
    /// Opens the folder at `path`, which is no link. A build for tests or
    /// for debugging renames only where [`guard`] lets it.
    pub fn open(path: &Path) -> io::Result<Self> {
        let folder = File::options()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(path)?;
        if cfg!(any(test, debug_assertions)) && !guard::is_for_tests(path, &folder)? {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "a debug build renames only in ~/.cache/harvest and in the folders of its tests",
            ));
        }
        let device = folder.metadata()?.dev();
        Ok(Self {
            folder,
            path: path.to_owned(),
            device,
        })
    }
}
