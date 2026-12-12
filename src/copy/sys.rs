// SPDX-License-Identifier: GPL-3.0-or-later

//! The system calls of copying that the standard library does not wrap.

#![allow(unsafe_code, reason = "calls of the system without a safe wrapper")]

use std::ffi::CString;
use std::fs::File;
use std::io;
use std::mem::MaybeUninit;
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::FileExt;
use std::path::Path;

/// `f_type` of FAT file systems and of exFAT, from `linux/magic.h` and
/// `fs/exfat`.
const MSDOS_SUPER_MAGIC: i64 = 0x4d44;
const EXFAT_SUPER_MAGIC: i64 = 0x2011_BAB0;
/// `f_type` of ramfs, from `linux/magic.h`.
pub(crate) const RAMFS_MAGIC: i64 = 0x8584_58F6;
/// `f_type` of tmpfs, from `linux/magic.h`.
const TMPFS_MAGIC: i64 = 0x0102_1994;
/// File systems that keep a time to the nanosecond: ext2/3/4, btrfs, XFS,
/// tmpfs and ramfs.
const EXACT_TIME: [i64; 5] = [0xEF53, 0x9123_683E, 0x5846_5342, TMPFS_MAGIC, RAMFS_MAGIC];

fn c_path(path: &Path) -> io::Result<CString> {
    CString::new(path.as_os_str().as_bytes())
        .map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))
}

fn checked(result: libc::c_int) -> io::Result<()> {
    if result == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// Moves `from` to `to`, failing with `EEXIST` if `to` exists.
pub(super) fn rename_no_replace(from: &Path, to: &Path) -> io::Result<()> {
    let (from, to) = (c_path(from)?, c_path(to)?);
    // SAFETY: both paths are valid NUL-terminated strings for the call.
    checked(unsafe {
        libc::renameat2(
            libc::AT_FDCWD,
            from.as_ptr(),
            libc::AT_FDCWD,
            to.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    })
}

/// Flushes the whole file system of `file`.
pub(super) fn syncfs(file: &File) -> io::Result<()> {
    // SAFETY: a valid descriptor, borrowed for the call.
    checked(unsafe { libc::syncfs(file.as_raw_fd()) })
}

/// The kernel will read `file` from start to end.
pub(super) fn advise_sequential(file: &File) {
    // SAFETY: a valid descriptor; the advice changes no data.
    unsafe {
        libc::posix_fadvise(file.as_raw_fd(), 0, 0, libc::POSIX_FADV_SEQUENTIAL);
    }
}

/// Drops the clean pages of `file` from memory, so that the next read comes
/// from the device.
pub(super) fn drop_cache(file: &File) {
    // SAFETY: a valid descriptor; the advice changes no data.
    unsafe {
        libc::posix_fadvise(file.as_raw_fd(), 0, 0, libc::POSIX_FADV_DONTNEED);
    }
}

/// The bytes of a read past the caches: a block of any device.
const DIRECT: usize = 4096;

/// Reads the start of `path` from the device itself, past every cache
/// (`O_DIRECT`). `EINVAL` where the file system has no such reads.
pub(super) fn read_direct(path: &Path) -> io::Result<()> {
    let file = crate::source_file::open_direct(path)?;
    // The memory of a read past the caches is aligned to a block.
    let mut buffer = vec![0_u8; 2 * DIRECT];
    let start = buffer.as_ptr().align_offset(DIRECT);
    let block = buffer
        .get_mut(start..start + DIRECT)
        .ok_or_else(|| io::Error::other("no aligned memory"))?;
    file.read_at(block, 0).map(|_| ())
}

/// The block device `device` is still there with its medium: its folder
/// in `/sys` is gone when a reader is pulled out, and its size is 0 when a
/// card is pulled out of a reader. `None` when it cannot be told.
pub(super) fn block_device_present(device: u64) -> Option<bool> {
    let size = format!(
        "/sys/dev/block/{}:{}/size",
        libc::major(device),
        libc::minor(device)
    );
    match std::fs::read_to_string(size) {
        Ok(size) => Some(size.trim() != "0"),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Some(false),
        Err(_) => None,
    }
}

/// The type of the file system of `file`.
pub(crate) fn file_system_type(file: &File) -> io::Result<i64> {
    let mut stat = MaybeUninit::<libc::statfs>::uninit();
    // SAFETY: a valid descriptor and a buffer of the right size.
    checked(unsafe { libc::fstatfs(file.as_raw_fd(), stat.as_mut_ptr()) })?;
    // SAFETY: fstatfs succeeded, so it filled the buffer.
    Ok(unsafe { stat.assume_init() }.f_type)
}

/// What is at `path` is only in the memory of the sandbox, gone once the app
/// closes: on tmpfs, where the root is on one too. A folder of the computer
/// the sandbox has no access to is such a one: at its path the sandbox has
/// an empty folder of its own, or lets the app make it.
pub(crate) fn is_in_sandbox_memory(path: &Path) -> io::Result<bool> {
    let on_tmpfs = |path| file_system_type(&File::open(path)?).map(|kind| kind == TMPFS_MAGIC);
    Ok(on_tmpfs(Path::new("/"))? && on_tmpfs(path)?)
}

/// What the system tells of the file system of `file`.
pub(crate) fn statvfs(file: &File) -> io::Result<libc::statvfs> {
    let mut stat = MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: a valid descriptor and a buffer of the right size.
    checked(unsafe { libc::fstatvfs(file.as_raw_fd(), stat.as_mut_ptr()) })?;
    // SAFETY: fstatvfs succeeded, so it filled the buffer.
    Ok(unsafe { stat.assume_init() })
}

/// The bytes free for a user on the file system of `file`.
pub(super) fn free_space(file: &File) -> io::Result<u64> {
    let stat = statvfs(file)?;
    Ok(stat.f_bavail.saturating_mul(stat.f_frsize))
}

/// How far a time written to the file system of `file` may be from what
/// was asked, in nanoseconds: FAT keeps 2 s and exFAT 10 ms. One it does
/// not know gets the widest.
pub(crate) fn time_resolution_ns(file: &File) -> i64 {
    const FAT: i64 = 2_000_000_000;
    match file_system_type(file) {
        Ok(MSDOS_SUPER_MAGIC) | Err(_) => FAT,
        Ok(EXFAT_SUPER_MAGIC) => 10_000_000,
        Ok(kind) if EXACT_TIME.contains(&kind) => 1,
        Ok(_) => FAT,
    }
}
