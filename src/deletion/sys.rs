// SPDX-License-Identifier: GPL-3.0-or-later

//! The system calls of a deletion: everything on the card is named relative
//! to an open folder, and no symbolic link is followed.

#![allow(unsafe_code, reason = "calls of the system without a safe wrapper")]

use std::ffi::OsStr;
use std::fs::File;
use std::io;
use std::mem::MaybeUninit;
use std::os::fd::AsRawFd;

use crate::at::{c_name, checked};

/// Removes the file `name` of `folder`; a folder is not one.
pub(super) fn unlink(folder: &File, name: &OsStr) -> io::Result<()> {
    let name = c_name(name)?;
    // SAFETY: an open descriptor, and a string that ends with NUL.
    checked(unsafe { libc::unlinkat(folder.as_raw_fd(), name.as_ptr(), 0) }).map(drop)
}

/// The file system of `folder` takes no writes.
pub(super) fn is_read_only(folder: &File) -> io::Result<bool> {
    let mut stat = MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: a valid descriptor and a buffer of the right size.
    checked(unsafe { libc::fstatvfs(folder.as_raw_fd(), stat.as_mut_ptr()) })?;
    // SAFETY: fstatvfs succeeded, so it filled the buffer.
    Ok(unsafe { stat.assume_init() }.f_flag & libc::ST_RDONLY != 0)
}
