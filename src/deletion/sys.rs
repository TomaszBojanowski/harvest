// SPDX-License-Identifier: GPL-3.0-or-later

//! The system calls of a deletion: everything on the card is named relative
//! to an open folder, and no symbolic link is followed.

#![allow(unsafe_code, reason = "calls of the system without a safe wrapper")]

use std::ffi::{CString, OsStr};
use std::fs::File;
use std::io;
use std::mem::MaybeUninit;
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::ffi::OsStrExt;

/// What a name in a folder stands for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stat {
    pub is_file: bool,
    pub device: u64,
    pub inode: u64,
    pub size: u64,
    pub mtime_ns: i64,
}

fn c_name(name: &OsStr) -> io::Result<CString> {
    let bytes = name.as_bytes();
    // A name, never a path.
    if bytes.is_empty() || bytes.contains(&b'/') || bytes == b"." || bytes == b".." {
        return Err(io::Error::from_raw_os_error(libc::EINVAL));
    }
    CString::new(bytes).map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))
}

fn checked(result: libc::c_int) -> io::Result<libc::c_int> {
    if result < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(result)
    }
}

/// The folder `name` in `folder`; a link to one is not.
pub fn open_folder(folder: &File, name: &OsStr) -> io::Result<File> {
    let name = c_name(name)?;
    let flags = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;
    // SAFETY: an open descriptor, and a string that ends with NUL.
    let opened = checked(unsafe { libc::openat(folder.as_raw_fd(), name.as_ptr(), flags) })?;
    // SAFETY: openat gave this descriptor, and nothing else has it.
    Ok(unsafe { File::from_raw_fd(opened) })
}

/// What `name` in `folder` is, a link as itself.
pub fn stat(folder: &File, name: &OsStr) -> io::Result<Stat> {
    let name = c_name(name)?;
    let mut stat = MaybeUninit::<libc::stat>::uninit();
    // SAFETY: an open descriptor, a string that ends with NUL, and a buffer
    // of the right size.
    checked(unsafe {
        libc::fstatat(
            folder.as_raw_fd(),
            name.as_ptr(),
            stat.as_mut_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    })?;
    // SAFETY: fstatat succeeded, so it filled the buffer.
    let stat = unsafe { stat.assume_init() };
    Ok(Stat {
        is_file: stat.st_mode & libc::S_IFMT == libc::S_IFREG,
        device: stat.st_dev,
        inode: stat.st_ino,
        size: stat.st_size.cast_unsigned(),
        mtime_ns: stat
            .st_mtime
            .saturating_mul(1_000_000_000)
            .saturating_add(stat.st_mtime_nsec),
    })
}

/// Removes the file `name` of `folder`; a folder is not one.
pub fn unlink(folder: &File, name: &OsStr) -> io::Result<()> {
    let name = c_name(name)?;
    // SAFETY: an open descriptor, and a string that ends with NUL.
    checked(unsafe { libc::unlinkat(folder.as_raw_fd(), name.as_ptr(), 0) }).map(drop)
}

/// The file system of `folder` takes no writes.
pub fn is_read_only(folder: &File) -> io::Result<bool> {
    let mut stat = MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: a valid descriptor and a buffer of the right size.
    checked(unsafe { libc::fstatvfs(folder.as_raw_fd(), stat.as_mut_ptr()) })?;
    // SAFETY: fstatvfs succeeded, so it filled the buffer.
    Ok(unsafe { stat.assume_init() }.f_flag & libc::ST_RDONLY != 0)
}
