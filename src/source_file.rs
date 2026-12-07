// SPDX-License-Identifier: GPL-3.0-or-later

//! Reading a card or a chosen folder so that it stays as it was (PLAN.md
//! 1.1, 8). A plain read updates the time of access of a file, and on a
//! card that is a write to its folder entry: every file and folder of a
//! source is opened here, read-only and with `O_NOATIME`.
//!
//! Only the owner of a file may ask for `O_NOATIME`. Where the system
//! refuses it (a folder of someone else) the file is opened plainly, which
//! is not an error, and the debug log says so.

#![allow(
    unsafe_code,
    reason = "reading a folder through a descriptor has no safe wrapper in std"
)]

use std::ffi::{CStr, OsString};
use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::fd::{FromRawFd, IntoRawFd, OwnedFd};
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::ptr::NonNull;

use gtk::glib;

/// Opens `path` for reading with `extra` flags, without touching its time
/// of access when the system allows that.
fn open_with(path: &Path, extra: i32) -> io::Result<File> {
    let open = |flags| OpenOptions::new().read(true).custom_flags(flags).open(path);
    match open(extra | libc::O_NOATIME) {
        Err(e) if e.raw_os_error() == Some(libc::EPERM) => {
            glib::g_debug!(
                "harvest",
                "{} is not ours: reading it may update its time of access",
                path.display()
            );
            open(extra)
        }
        other => other,
    }
}

/// Opens the file at `path` for reading.
pub(crate) fn open(path: &Path) -> io::Result<File> {
    open_with(path, 0)
}

/// Opens the file at `path` for reads past every cache (`O_DIRECT`).
pub(crate) fn open_direct(path: &Path) -> io::Result<File> {
    open_with(path, libc::O_DIRECT)
}

/// An entry of a folder.
#[derive(Debug)]
pub(crate) struct Entry {
    pub(crate) name: OsString,
    pub(crate) path: PathBuf,
    /// A folder itself, not a link to one.
    pub(crate) is_dir: bool,
}

/// The entries of a folder, without `.` and `..`.
#[derive(Debug)]
pub(crate) struct Entries {
    dir: NonNull<libc::DIR>,
    folder: PathBuf,
    failed: bool,
}

/// Lists the folder at `path`.
pub(crate) fn read_dir(path: &Path) -> io::Result<Entries> {
    let file = open_with(path, libc::O_DIRECTORY)?;
    let fd = OwnedFd::from(file).into_raw_fd();
    // SAFETY: `fd` is an open descriptor of a folder; on success the stream
    // owns it.
    let dir = unsafe { libc::fdopendir(fd) };
    match NonNull::new(dir) {
        Some(dir) => Ok(Entries {
            dir,
            folder: path.to_owned(),
            failed: false,
        }),
        None => {
            let error = io::Error::last_os_error();
            // SAFETY: the call failed, so `fd` is still ours to close.
            drop(unsafe { OwnedFd::from_raw_fd(fd) });
            Err(error)
        }
    }
}

impl Iterator for Entries {
    type Item = io::Result<Entry>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.failed {
            return None;
        }
        loop {
            // SAFETY: the location of errno of this thread is always valid;
            // readdir sets it only on an error, so it starts at zero.
            unsafe { *libc::__errno_location() = 0 };
            // SAFETY: `dir` is an open stream used by this thread alone.
            let entry = unsafe { libc::readdir64(self.dir.as_ptr()) };
            if entry.is_null() {
                let error = io::Error::last_os_error();
                if error.raw_os_error() == Some(0) {
                    return None;
                }
                self.failed = true;
                return Some(Err(error));
            }
            // SAFETY: readdir returned a valid entry, alive until the next
            // call on this stream, with a NUL-terminated name.
            let (name, kind) = unsafe {
                (
                    CStr::from_ptr((*entry).d_name.as_ptr()).to_bytes().to_vec(),
                    (*entry).d_type,
                )
            };
            if matches!(name.as_slice(), b"." | b"..") {
                continue;
            }
            let name = OsString::from_vec(name);
            let path = self.folder.join(&name);
            let is_dir = match kind {
                libc::DT_DIR => true,
                libc::DT_UNKNOWN => match fs::symlink_metadata(&path) {
                    Ok(meta) => meta.is_dir(),
                    Err(e) => return Some(Err(e)),
                },
                _ => false,
            };
            return Some(Ok(Entry { name, path, is_dir }));
        }
    }
}

impl Drop for Entries {
    fn drop(&mut self) {
        // SAFETY: the stream is open and is not used after this.
        unsafe { libc::closedir(self.dir.as_ptr()) };
    }
}

#[cfg(test)]
mod tests {
    use std::fs::FileTimes;
    use std::io::Read;
    use std::os::unix::fs::MetadataExt;
    use std::time::{Duration, SystemTime};

    use super::*;
    use crate::testutil::TestDir;

    /// An access time older than the modification, which a plain read
    /// under `relatime` would update.
    fn make_access_old(path: &Path) -> (i64, i64) {
        let now = SystemTime::now();
        let handle = File::open(path).unwrap();
        handle
            .set_times(
                FileTimes::new()
                    .set_accessed(now - Duration::from_secs(5 * 86_400))
                    .set_modified(now),
            )
            .unwrap();
        let m = fs::metadata(path).unwrap();
        (m.atime(), m.atime_nsec())
    }

    fn accessed(path: &Path) -> (i64, i64) {
        let m = fs::metadata(path).unwrap();
        (m.atime(), m.atime_nsec())
    }

    #[test]
    fn reading_a_file_keeps_its_time_of_access() {
        let dir = TestDir::new();
        let path = dir.write("P1.JPG", &[7; 5000]);
        let before = make_access_old(&path);
        let mut data = Vec::new();
        open(&path).unwrap().read_to_end(&mut data).unwrap();
        assert_eq!(data.len(), 5000);
        assert_eq!(accessed(&path), before);
    }

    #[test]
    fn listing_a_folder_keeps_its_time_of_access() {
        let dir = TestDir::new();
        dir.write("a/P1.JPG", b"x");
        dir.write("a/sub/P2.JPG", b"y");
        let folder = dir.path().join("a");
        let before = make_access_old(&folder);
        let mut found: Vec<(String, bool)> = read_dir(&folder)
            .unwrap()
            .map(|e| {
                let e = e.unwrap();
                assert_eq!(e.path, folder.join(&e.name));
                (e.name.to_string_lossy().into_owned(), e.is_dir)
            })
            .collect();
        found.sort();
        assert_eq!(
            found,
            [("P1.JPG".to_owned(), false), ("sub".to_owned(), true)]
        );
        assert_eq!(accessed(&folder), before);
    }

    #[test]
    fn a_link_to_a_folder_is_not_a_folder() {
        let dir = TestDir::new();
        dir.write("target/a", b"x");
        dir.write("list/b", b"y");
        std::os::unix::fs::symlink(dir.path().join("target"), dir.path().join("list/link"))
            .unwrap();
        let entry = read_dir(&dir.path().join("list"))
            .unwrap()
            .map(Result::unwrap)
            .find(|e| e.name == "link")
            .unwrap();
        assert!(!entry.is_dir);
    }

    #[test]
    fn a_file_of_someone_else_opens_plainly() {
        // Not ours unless the tests run as root, and readable by all.
        let path = Path::new("/etc/passwd");
        let mut byte = [0];
        assert_eq!(open(path).unwrap().read(&mut byte).unwrap(), 1);
    }

    #[test]
    fn what_is_not_there_is_an_error() {
        let dir = TestDir::new();
        assert!(open(&dir.path().join("none")).is_err());
        assert!(read_dir(&dir.path().join("none")).is_err());
        let file = dir.write("file", b"x");
        assert!(read_dir(&file).is_err());
    }
}
