// SPDX-License-Identifier: GPL-3.0-or-later

//! Copying one file so that the copy is known to be whole (PLAN.md 4.5,
//! D33, D39). It knows nothing of imports or windows.
//!
//! The bytes read from the card go to the SHA-1 and to a `.part` file at
//! once, in one read. The copy is then read back past the page cache and
//! compared; on a difference the file is written once more. Only then does
//! it get its time and its name, in this order:
//!
//! 1. the time of the card, `fsync`;
//! 2. the final name, never over an existing file;
//! 3. `fsync` of the same open file, and of the folder.
//!
//! The second `fsync` matters on FAT32: without it a power cut while the
//! next file is written leaves 0 bytes under the final name. The file stays
//! open from the first write until the caller drops its [`Part`].
//!
//! Every call that can fail goes through [`Fs`], so that the tests can make
//! it fail. The source is opened read-only and without touching its time
//! of access, which on a card would be a write.

mod sys;

use std::fmt;
use std::fs::{self, File, FileTimes, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{FileExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use sha1::{Digest, Sha1};

pub(crate) use sys::{
    RAMFS_MAGIC, file_system_type, is_in_sandbox_memory, statvfs, time_resolution_ns,
};

/// How much is read and written at a time.
pub(crate) const CHUNK: usize = 4 * 1024 * 1024;

/// What copying asks of the system. The methods are what they say; the
/// tests override single ones to make them fail.
pub(crate) trait Fs: Sync {
    fn open_source(&self, path: &Path) -> io::Result<File> {
        crate::source_file::open(path)
    }

    fn read_source(&self, source: &mut File, buffer: &mut [u8]) -> io::Result<usize> {
        source.read(buffer)
    }

    fn write_part(&self, part: &mut File, data: &[u8]) -> io::Result<()> {
        part.write_all(data)
    }

    fn read_back(&self, part: &File, buffer: &mut [u8], offset: u64) -> io::Result<usize> {
        part.read_at(buffer, offset)
    }

    fn set_time(&self, part: &File, mtime_ns: i64) -> io::Result<()> {
        part.set_times(FileTimes::new().set_modified(system_time(mtime_ns)))
    }

    /// `fsync` before the file has its name.
    fn sync_part(&self, part: &File) -> io::Result<()> {
        part.sync_all()
    }

    fn rename_no_replace(&self, from: &Path, to: &Path) -> io::Result<()> {
        sys::rename_no_replace(from, to)
    }

    fn hard_link(&self, from: &Path, to: &Path) -> io::Result<()> {
        fs::hard_link(from, to)
    }

    /// `fsync` of the same open file after it got its name (D39).
    fn sync_named(&self, file: &File) -> io::Result<()> {
        file.sync_all()
    }

    fn sync_folder(&self, folder: &File) -> io::Result<()> {
        folder.sync_all()
    }

    fn sync_file_system(&self, folder: &File) -> io::Result<()> {
        sys::syncfs(folder)
    }

    /// The bytes free on the file system of `folder`.
    fn free_space(&self, folder: &Path) -> io::Result<u64> {
        sys::free_space(&File::open(folder)?)
    }

    /// A file of 4 GiB fits in the file system of `folder`: not on FAT.
    fn keeps_large_files(&self, folder: &Path) -> io::Result<bool> {
        keeps_large_files(folder)
    }

    /// Reads the start of `path` from the device itself, past the caches
    /// that still answer for a card already pulled out (`O_DIRECT`, D43).
    /// `EINVAL` where the file system has no such reads.
    fn read_from_device(&self, path: &Path) -> io::Result<()> {
        sys::read_direct(path)
    }

    /// The system said the source was removed.
    fn source_removed(&self) -> bool {
        false
    }

    /// The device that holds `path`.
    fn device_of(&self, path: &Path) -> io::Result<u64> {
        fs::metadata(path).map(|m| m.dev())
    }

    /// The block device `device` is there with its medium; `None` when it
    /// is no block device or it cannot be told.
    fn device_present(&self, device: u64) -> Option<bool> {
        sys::block_device_present(device)
    }
}

/// The system as it is.
pub(crate) struct RealFs;

impl Fs for RealFs {}

/// The file to copy, as the plan of the import has it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Source<'a> {
    pub(crate) path: &'a Path,
    pub(crate) size: u64,
    pub(crate) mtime_ns: i64,
}

#[derive(Debug)]
pub(crate) enum CopyError {
    /// Reading the source failed: the card may be gone.
    Source(io::Error),
    /// The source does not have the size the plan says.
    SourceChanged { expected: u64, found: u64 },
    /// Writing, syncing or naming the copy failed.
    Target(io::Error),
    /// The disk of the destination is full.
    NoSpace,
    /// The copy differs from the source, twice.
    Mismatch,
    /// A file already has the final name.
    TargetExists,
    /// The destination can refuse to replace a file neither by a rename
    /// nor by a hard link.
    CannotKeepFiles,
}

impl fmt::Display for CopyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Source(e) => write!(f, "cannot read the source: {e}"),
            Self::SourceChanged { expected, found } => {
                write!(f, "the source has {found} bytes, not {expected}")
            }
            Self::Target(e) => write!(f, "cannot write the copy: {e}"),
            Self::NoSpace => write!(f, "the disk is full"),
            Self::Mismatch => write!(f, "the copy differs from the source"),
            Self::TargetExists => write!(f, "a file with this name exists"),
            Self::CannotKeepFiles => write!(f, "the destination cannot refuse to overwrite"),
        }
    }
}

impl std::error::Error for CopyError {}

impl CopyError {
    /// What the system said, to be told in a sentence of the window: the
    /// error of reading or writing, a full disk as the system words it.
    /// Its own words, in English, only for what the system did not say.
    pub(crate) fn system_error(&self) -> io::Error {
        match self {
            Self::Source(e) | Self::Target(e) => (e.raw_os_error()).map_or_else(
                || io::Error::new(e.kind(), e.to_string()),
                io::Error::from_raw_os_error,
            ),
            Self::NoSpace => io::Error::from_raw_os_error(libc::ENOSPC),
            other => io::Error::other(other.to_string()),
        }
    }
}

pub(crate) fn target_error(e: io::Error) -> CopyError {
    match e.raw_os_error() {
        Some(libc::ENOSPC | libc::EDQUOT) => CopyError::NoSpace,
        _ => CopyError::Target(e),
    }
}

/// The file system does not have this kind of rename.
pub(crate) fn unsupported(e: &io::Error) -> bool {
    matches!(
        e.raw_os_error(),
        Some(libc::EINVAL | libc::ENOSYS | libc::ENOTSUP)
    )
}

fn system_time(ns: i64) -> SystemTime {
    let offset = Duration::from_nanos(ns.unsigned_abs());
    if ns >= 0 {
        UNIX_EPOCH + offset
    } else {
        UNIX_EPOCH - offset
    }
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// A copy on its way: a `.part` file, open, until it has its name. Dropped
/// before that, the file goes.
#[derive(Debug)]
pub(crate) struct Part {
    file: File,
    path: PathBuf,
    sha1: String,
    size: u64,
    named: bool,
}

impl Drop for Part {
    fn drop(&mut self) {
        if !self.named {
            let _ = fs::remove_file(&self.path);
        }
    }
}

/// Reads `source` once into a new file at `part_path`, with its SHA-1, and
/// syncs it. A file already at `part_path` is an error: it is not ours to
/// overwrite.
pub(crate) fn write_part<F: Fs>(
    fs: &F,
    source: &Source<'_>,
    part_path: &Path,
    buffer: &mut [u8],
    on_read: &dyn Fn(u64),
) -> Result<Part, CopyError> {
    let mut input = fs.open_source(source.path).map_err(CopyError::Source)?;
    sys::advise_sequential(&input);
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(part_path)
        .map_err(target_error)?;
    let mut part = Part {
        file,
        path: part_path.to_owned(),
        sha1: String::new(),
        size: 0,
        named: false,
    };
    let mut sum = Sha1::new();
    part.size = read_whole(fs, &mut input, buffer, &mut |data| {
        sum.update(data);
        fs.write_part(&mut part.file, data).map_err(target_error)?;
        on_read(data.len() as u64);
        Ok(())
    })?;
    if part.size != source.size {
        return Err(CopyError::SourceChanged {
            expected: source.size,
            found: part.size,
        });
    }
    fs.sync_part(&part.file).map_err(target_error)?;
    // A second try reads the card again, not this memory.
    sys::drop_cache(&input);
    part.sha1 = hex(&sum.finalize());
    Ok(part)
}

/// Reads `input` to its end, each piece to `take`; how much it was.
fn read_whole<F: Fs>(
    fs: &F,
    input: &mut File,
    buffer: &mut [u8],
    take: &mut dyn FnMut(&[u8]) -> Result<(), CopyError>,
) -> Result<u64, CopyError> {
    let mut size = 0;
    loop {
        let read = match fs.read_source(input, buffer) {
            Ok(0) => return Ok(size),
            Ok(read) => read,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(CopyError::Source(e)),
        };
        take(&buffer[..read])?;
        size += read as u64;
    }
}

/// The SHA-1 of `source`, read once and written nowhere: for a file that
/// may already be at the destination (D33).
pub(crate) fn sum_source<F: Fs>(
    fs: &F,
    source: &Source<'_>,
    buffer: &mut [u8],
    on_read: &dyn Fn(u64),
) -> Result<String, CopyError> {
    let mut input = fs.open_source(source.path).map_err(CopyError::Source)?;
    sys::advise_sequential(&input);
    let mut sum = Sha1::new();
    let size = read_whole(fs, &mut input, buffer, &mut |data| {
        sum.update(data);
        on_read(data.len() as u64);
        Ok(())
    })?;
    sys::drop_cache(&input);
    if size != source.size {
        return Err(CopyError::SourceChanged {
            expected: source.size,
            found: size,
        });
    }
    Ok(hex(&sum.finalize()))
}

/// The SHA-1 of the file of `size` bytes at `path` of a source, read
/// outside an import; `None` once `stop` is set.
pub(crate) fn sum_of_source(
    path: &Path,
    size: u64,
    stop: &AtomicBool,
) -> Result<Option<String>, CopyError> {
    let mut input = RealFs.open_source(path).map_err(CopyError::Source)?;
    let mut buffer = vec![0; CHUNK];
    let mut sum = Sha1::new();
    let mut found = 0;
    loop {
        if stop.load(Ordering::Relaxed) {
            return Ok(None);
        }
        match RealFs.read_source(&mut input, &mut buffer) {
            Ok(0) => break,
            Ok(read) => {
                sum.update(&buffer[..read]);
                found += read as u64;
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(CopyError::Source(e)),
        }
    }
    sys::drop_cache(&input);
    if found != size {
        return Err(CopyError::SourceChanged {
            expected: size,
            found,
        });
    }
    Ok(Some(hex(&sum.finalize())))
}

/// `part` once its copy on disk is known to match, after writing it once
/// more if it did not.
pub(crate) fn verified<F: Fs>(
    fs: &F,
    source: &Source<'_>,
    part: Part,
    buffer: &mut [u8],
    on_read: &dyn Fn(u64),
) -> Result<Part, CopyError> {
    if part.matches_on_disk(fs, buffer)? {
        return Ok(part);
    }
    let path = part.path.clone();
    drop(part);
    let part = write_part(fs, source, &path, buffer, on_read)?;
    if part.matches_on_disk(fs, buffer)? {
        Ok(part)
    } else {
        Err(CopyError::Mismatch)
    }
}

impl Part {
    /// The SHA-1 of what was read from the source.
    pub(crate) fn sha1(&self) -> &str {
        &self.sha1
    }

    /// Reads the copy back past the page cache and compares it.
    fn matches_on_disk<F: Fs>(&self, fs: &F, buffer: &mut [u8]) -> Result<bool, CopyError> {
        let (sha1, size) = sum_of_open(fs, &self.file, buffer)?;
        Ok(size == self.size && sha1 == self.sha1)
    }

    /// Gives the verified copy the time of the source and the name
    /// `target`, in the order of D39. `Ok(true)` when the file system kept
    /// the time, to its resolution. [`CopyError::TargetExists`] leaves the
    /// `.part`, so that the caller can try another name.
    pub(crate) fn install<F: Fs>(
        &mut self,
        fs: &F,
        source: &Source<'_>,
        target: &Path,
    ) -> Result<bool, CopyError> {
        fs.set_time(&self.file, source.mtime_ns)
            .map_err(target_error)?;
        fs.sync_part(&self.file).map_err(target_error)?;
        take_name(fs, &self.file, &self.path, target)?;
        self.named = true;
        fs.sync_named(&self.file).map_err(target_error)?;
        if let Some(folder) = target.parent() {
            sync_folder(fs, folder).map_err(target_error)?;
        }
        has_time(&self.file, source.mtime_ns)
    }
}

/// `file` has the time `mtime_ns`, as closely as its file system keeps one.
pub(crate) fn has_time(file: &File, mtime_ns: i64) -> Result<bool, CopyError> {
    let kept = file.metadata().map_err(CopyError::Target)?.mtime_ns_total();
    Ok((kept - i128::from(mtime_ns)).abs() < i128::from(time_resolution_ns(file)))
}

/// Gives the open `file` at `from` the name `to`: the rename that never
/// replaces a file, or a hard link where the file system does not have it.
pub(crate) fn take_name<F: Fs>(
    fs: &F,
    file: &File,
    from: &Path,
    to: &Path,
) -> Result<(), CopyError> {
    let renamed = fs.rename_no_replace(from, to);
    match &renamed {
        Ok(()) => return Ok(()),
        Err(e) if e.raw_os_error() == Some(libc::EEXIST) => {
            return Err(CopyError::TargetExists);
        }
        Err(e) if !unsupported(e) => return Err(target_error(renamed.unwrap_err())),
        Err(_) => {}
    }
    let linked = fs.hard_link(from, to);
    // Over NFS a link can report an error and still have happened: the
    // count of links of the open file says.
    let links = file.metadata().map_err(CopyError::Target)?.nlink();
    match linked {
        _ if links == 2 => {}
        Err(e) if e.raw_os_error() == Some(libc::EEXIST) => {
            return Err(CopyError::TargetExists);
        }
        Err(e) => return Err(target_error(e)),
        Ok(()) => return Err(CopyError::CannotKeepFiles),
    }
    fs::remove_file(from).map_err(target_error)
}

/// The nanoseconds of the time of modification.
trait MtimeNs {
    fn mtime_ns_total(&self) -> i128;
}

impl MtimeNs for fs::Metadata {
    fn mtime_ns_total(&self) -> i128 {
        i128::from(self.mtime()) * 1_000_000_000 + i128::from(self.mtime_nsec())
    }
}

/// Reads the start of `path` plainly, its pages dropped first: where the
/// file system has no reads past the caches.
pub(crate) fn read_start<F: Fs>(fs: &F, path: &Path) -> io::Result<()> {
    let mut file = fs.open_source(path)?;
    sys::drop_cache(&file);
    let mut buffer = [0_u8; 4096];
    fs.read_source(&mut file, &mut buffer).map(|_| ())
}

/// `fsync` of `folder`, or of its whole file system where a folder cannot
/// be synced.
pub(crate) fn sync_folder<F: Fs>(fs: &F, folder: &Path) -> io::Result<()> {
    sync_open_folder(fs, &File::open(folder)?)
}

/// The same of a folder that is open.
pub(crate) fn sync_open_folder<F: Fs>(fs: &F, folder: &File) -> io::Result<()> {
    match fs.sync_folder(folder) {
        Err(e) if unsupported(&e) => fs.sync_file_system(folder),
        other => other,
    }
}

/// Makes `folder` and the folders above it, each synced into its parent, so
/// that a power cut does not lose a folder with verified files in it.
pub(crate) fn make_folder<F: Fs>(fs: &F, folder: &Path) -> Result<(), CopyError> {
    let missing: Vec<&Path> = folder
        .ancestors()
        .take_while(|path| !path.as_os_str().is_empty() && !path.exists())
        .collect();
    for path in missing.into_iter().rev() {
        match fs::create_dir(path) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(target_error(e)),
        }
        if let Some(parent) = path.parent() {
            sync_folder(fs, parent).map_err(target_error)?;
        }
    }
    Ok(())
}

/// The SHA-1 and length of the file at `path`, read past the page cache:
/// what is really on the disk.
pub(crate) fn sum_on_disk<F: Fs>(
    fs: &F,
    path: &Path,
    buffer: &mut [u8],
) -> Result<(String, u64), CopyError> {
    // A file already there is only compared: not even its time of access.
    let file = crate::source_file::open(path).map_err(CopyError::Target)?;
    sum_of_open(fs, &file, buffer)
}

/// The SHA-1 and length of the open `file`, read past the page cache.
fn sum_of_open<F: Fs>(fs: &F, file: &File, buffer: &mut [u8]) -> Result<(String, u64), CopyError> {
    sys::drop_cache(file);
    let mut sum = Sha1::new();
    let mut offset = 0;
    loop {
        let read = match fs.read_back(file, buffer, offset) {
            Ok(0) => break,
            Ok(read) => read,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(CopyError::Target(e)),
        };
        sum.update(&buffer[..read]);
        offset += read as u64;
    }
    sys::drop_cache(file);
    Ok((hex(&sum.finalize()), offset))
}

/// Finds out before an import whether `folder` can refuse to replace a
/// file (D39), with hidden files of its own that it removes.
pub(crate) fn check_keeps_files<F: Fs>(fs: &F, folder: &Path) -> Result<(), CopyError> {
    let name =
        |suffix: &str| folder.join(format!(".harvest-probe-{}-{suffix}", std::process::id()));
    keeps_files_with(fs, name)
}

/// The suffixes of the names of the files [`keeps_files_with`] makes.
pub(crate) const PROBES: [&str; 3] = ["a", "b", "c"];

/// The same with files of the names `name` gives for [`PROBES`].
pub(crate) fn keeps_files_with<F: Fs>(
    fs: &F,
    name: impl Fn(&str) -> PathBuf,
) -> Result<(), CopyError> {
    let [first, second, third] = PROBES.map(name);
    let result = (|| {
        File::create_new(&first).map_err(target_error)?;
        File::create_new(&second).map_err(target_error)?;
        match fs.rename_no_replace(&first, &second) {
            Err(e) if e.raw_os_error() == Some(libc::EEXIST) => Ok(()),
            // It replaced the file: the flag means nothing here.
            Ok(()) => Err(CopyError::CannotKeepFiles),
            Err(e) if unsupported(&e) => match fs.hard_link(&first, &third) {
                Ok(()) => Ok(()),
                Err(_) => Err(CopyError::CannotKeepFiles),
            },
            Err(e) => Err(target_error(e)),
        }
    })();
    for path in [&first, &second, &third] {
        let _ = fs::remove_file(path);
    }
    result
}

/// The smallest size that is too large for FAT.
const LARGE: u64 = 1 << 32;

/// Whether a file of 4 GiB fits in the file system of `folder`, tried and
/// not told from its type: a folder of the portal of a sandbox has the type
/// of the portal. An empty file of its own name is taken out of the folder
/// before it is told to have that size, so that nothing is left of it.
fn keeps_large_files(folder: &Path) -> io::Result<bool> {
    let name = |n: u32| folder.join(format!(".harvest-probe-{}-size-{n}", std::process::id()));
    let mut made = Err(io::ErrorKind::AlreadyExists.into());
    for n in 0..16 {
        let path = name(n);
        made = File::create_new(&path).map(|file| (file, path));
        match &made {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            _ => break,
        }
    }
    let (file, path) = made?;
    fs::remove_file(&path)?;
    match file.set_len(LARGE) {
        Err(e) if e.raw_os_error() == Some(libc::EFBIG) => Ok(false),
        // No room for it, which is told on its own, or no such call.
        _ => Ok(true),
    }
}

#[cfg(test)]
mod tests;
