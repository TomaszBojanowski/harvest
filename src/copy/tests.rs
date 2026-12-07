// SPDX-License-Identifier: GPL-3.0-or-later

//! Each test makes one thing fail through [`Fs`] and says what must be left
//! on disk. `build-aux/awaria-fat32.sh` runs the one on a real FAT32 image.

use std::os::unix::fs::MetadataExt;
use std::sync::Mutex;

use super::*;
use crate::testutil::TestDir;

const MTIME: i64 = 1_792_000_000_123_456_789;

fn data(len: usize) -> Vec<u8> {
    (0..len).map(|i| (i * 31 % 251) as u8).collect()
}

fn sum_of(bytes: &[u8]) -> String {
    hex(&Sha1::digest(bytes))
}

/// A source file with the time `MTIME`.
fn source_file(dir: &TestDir, len: usize) -> (PathBuf, Vec<u8>) {
    let bytes = data(len);
    let path = dir.write("card/P1.JPG", &bytes);
    File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_times(FileTimes::new().set_modified(system_time(MTIME)))
        .unwrap();
    (path, bytes)
}

fn source(path: &Path, len: usize) -> Source<'_> {
    Source {
        path,
        size: len as u64,
        mtime_ns: MTIME,
    }
}

/// The whole way of a file: `.part`, the read back, the name.
fn copy<F: Fs>(fs: &F, source: &Source<'_>, target: &Path) -> Result<(Part, bool), CopyError> {
    let folder = target.parent().unwrap();
    fs::create_dir_all(folder).unwrap();
    let mut buffer = vec![0; 64 * 1024];
    let part = write_part(fs, source, &folder.join(".part"), &mut buffer, &|_| {})?;
    let mut part = verified(fs, source, part, &mut buffer, &|_| {})?;
    let kept = part.install(fs, source, target)?;
    Ok((part, kept))
}

/// The names in `folder`.
fn names(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(folder)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

fn errno(code: i32) -> io::Error {
    io::Error::from_raw_os_error(code)
}

#[test]
fn a_copy_has_the_same_bytes_and_time_and_no_part_is_left() {
    let dir = TestDir::new();
    let (path, bytes) = source_file(&dir, 300_000);
    let target = dir.path().join("out/P1.JPG");
    let (part, kept) = copy(&RealFs, &source(&path, bytes.len()), &target).unwrap();
    assert!(kept);
    assert_eq!(part.sha1(), sum_of(&bytes));
    drop(part);
    assert_eq!(fs::read(&target).unwrap(), bytes);
    assert_eq!(
        fs::metadata(&target).unwrap().mtime_ns_total(),
        i128::from(MTIME)
    );
    assert_eq!(names(&dir.path().join("out")), ["P1.JPG"]);
}

#[test]
fn the_source_is_left_as_it_was() {
    let dir = TestDir::new();
    let (path, bytes) = source_file(&dir, 300_000);
    // An access time older than the modification: a plain read would
    // update it under relatime, and on a card that is a write.
    let accessed = MTIME - 86_400_000_000_000;
    File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_times(
            FileTimes::new()
                .set_accessed(system_time(accessed))
                .set_modified(system_time(MTIME)),
        )
        .unwrap();
    let times = |m: &fs::Metadata| {
        (
            (m.atime(), m.atime_nsec()),
            (m.mtime(), m.mtime_nsec()),
            (m.ctime(), m.ctime_nsec()),
            m.size(),
            m.mode(),
        )
    };
    let before = times(&fs::metadata(&path).unwrap());
    let target = dir.path().join("out/P1.JPG");
    drop(copy(&RealFs, &source(&path, bytes.len()), &target).unwrap());
    // Before the read below, which has a time of access of its own.
    let after = times(&fs::metadata(&path).unwrap());
    assert_eq!(after, before);
    assert_eq!(fs::read(&path).unwrap(), bytes);
}

/// Flips a byte of what is written, in the first `times` writes of a file.
struct FlipsAByte {
    times: Mutex<u32>,
}

impl Fs for FlipsAByte {
    fn write_part(&self, part: &mut File, data: &[u8]) -> io::Result<()> {
        let mut times = self.times.lock().unwrap();
        if *times > 0 {
            *times -= 1;
            let mut bad = data.to_vec();
            bad[data.len() / 2] ^= 0x40;
            return part.write_all(&bad);
        }
        part.write_all(data)
    }
}

#[test]
fn a_byte_changed_once_is_written_again() {
    let dir = TestDir::new();
    // One write of the buffer.
    let (path, bytes) = source_file(&dir, 60_000);
    let fs_flip = FlipsAByte {
        times: Mutex::new(1),
    };
    let target = dir.path().join("out/P1.JPG");
    drop(copy(&fs_flip, &source(&path, bytes.len()), &target).unwrap());
    assert_eq!(*fs_flip.times.lock().unwrap(), 0);
    assert_eq!(fs::read(&target).unwrap(), bytes);
    assert_eq!(names(&dir.path().join("out")), ["P1.JPG"]);
}

#[test]
fn a_byte_changed_twice_is_an_error_and_leaves_nothing() {
    let dir = TestDir::new();
    let (path, bytes) = source_file(&dir, 60_000);
    let fs_flip = FlipsAByte {
        times: Mutex::new(2),
    };
    let target = dir.path().join("out/P1.JPG");
    let result = copy(&fs_flip, &source(&path, bytes.len()), &target);
    assert!(matches!(result, Err(CopyError::Mismatch)), "{result:?}");
    assert!(names(&dir.path().join("out")).is_empty());
}

/// Fails the second read of the source: the card is pulled half way.
struct SourceFails(i32, Mutex<u32>);

impl Fs for SourceFails {
    fn read_source(&self, source: &mut File, buffer: &mut [u8]) -> io::Result<usize> {
        let mut reads = self.1.lock().unwrap();
        *reads += 1;
        if *reads == 2 {
            return Err(errno(self.0));
        }
        source.read(buffer)
    }
}

#[test]
fn an_error_of_the_card_half_way_leaves_nothing() {
    for code in [libc::EIO, libc::ENODEV] {
        let dir = TestDir::new();
        let (path, bytes) = source_file(&dir, 200_000);
        let target = dir.path().join("out/P1.JPG");
        let result = copy(
            &SourceFails(code, Mutex::new(0)),
            &source(&path, bytes.len()),
            &target,
        );
        assert!(
            matches!(&result, Err(CopyError::Source(e)) if e.raw_os_error() == Some(code)),
            "{result:?}"
        );
        assert!(names(&dir.path().join("out")).is_empty());
    }
}

/// The disk fills up at the second write.
struct DiskFull(Mutex<u32>);

impl Fs for DiskFull {
    fn write_part(&self, part: &mut File, data: &[u8]) -> io::Result<()> {
        let mut writes = self.0.lock().unwrap();
        *writes += 1;
        if *writes == 2 {
            part.write_all(&data[..data.len() / 2])?;
            return Err(errno(libc::ENOSPC));
        }
        part.write_all(data)
    }
}

#[test]
fn a_full_disk_is_said_and_leaves_nothing() {
    let dir = TestDir::new();
    let (path, bytes) = source_file(&dir, 200_000);
    let target = dir.path().join("out/P1.JPG");
    let result = copy(
        &DiskFull(Mutex::new(0)),
        &source(&path, bytes.len()),
        &target,
    );
    assert!(matches!(result, Err(CopyError::NoSpace)), "{result:?}");
    assert!(names(&dir.path().join("out")).is_empty());
}

#[test]
fn a_source_of_another_size_is_refused() {
    let dir = TestDir::new();
    let (path, bytes) = source_file(&dir, 1000);
    let target = dir.path().join("out/P1.JPG");
    let result = copy(&RealFs, &source(&path, bytes.len() + 1), &target);
    assert!(
        matches!(
            result,
            Err(CopyError::SourceChanged {
                expected: 1001,
                found: 1000
            })
        ),
        "{result:?}"
    );
    assert!(names(&dir.path().join("out")).is_empty());
}

#[test]
fn a_sum_of_a_source_of_another_size_is_refused() {
    let dir = TestDir::new();
    let (path, bytes) = source_file(&dir, 1000);
    // The same time as the plan, another size.
    let mut buffer = vec![0; 4096];
    let result = sum_source(
        &RealFs,
        &source(&path, bytes.len() + 1),
        &mut buffer,
        &|_| {},
    );
    assert!(
        matches!(
            result,
            Err(CopyError::SourceChanged {
                expected: 1001,
                found: 1000
            })
        ),
        "{result:?}"
    );
}

#[test]
fn an_existing_file_is_never_overwritten() {
    let dir = TestDir::new();
    let (path, bytes) = source_file(&dir, 10_000);
    let target = dir.write("out/P1.JPG", b"what was there");
    let folder = dir.path().join("out");
    let mut buffer = vec![0; 4096];
    let source = source(&path, bytes.len());
    let part = write_part(
        &RealFs,
        &source,
        &folder.join(".part"),
        &mut buffer,
        &|_| {},
    )
    .unwrap();
    let mut part = verified(&RealFs, &source, part, &mut buffer, &|_| {}).unwrap();
    let result = part.install(&RealFs, &source, &target);
    assert!(matches!(result, Err(CopyError::TargetExists)), "{result:?}");
    assert_eq!(fs::read(&target).unwrap(), b"what was there");
    // The `.part` waits for another name, which then works.
    assert_eq!(names(&folder), [".part", "P1.JPG"]);
    let other = folder.join("P1-1.JPG");
    assert!(part.install(&RealFs, &source, &other).unwrap());
    drop(part);
    assert_eq!(fs::read(&other).unwrap(), bytes);
    assert_eq!(names(&folder), ["P1-1.JPG", "P1.JPG"]);
}

#[test]
fn a_part_of_someone_else_is_not_overwritten() {
    let dir = TestDir::new();
    let (path, bytes) = source_file(&dir, 1000);
    let foreign = dir.write("out/.part", b"not ours");
    let mut buffer = vec![0; 4096];
    let result = write_part(
        &RealFs,
        &source(&path, bytes.len()),
        &foreign,
        &mut buffer,
        &|_| {},
    );
    assert!(matches!(result, Err(CopyError::Target(_))), "{result:?}");
    assert_eq!(fs::read(&foreign).unwrap(), b"not ours");
}

/// Writes down the calls that matter for the order of D39.
#[derive(Default)]
struct Spy(Mutex<Vec<&'static str>>);

impl Spy {
    fn note(&self, call: &'static str) {
        self.0.lock().unwrap().push(call);
    }
}

impl Fs for Spy {
    fn set_time(&self, part: &File, mtime_ns: i64) -> io::Result<()> {
        self.note("time");
        part.set_times(FileTimes::new().set_modified(system_time(mtime_ns)))
    }
    fn sync_part(&self, part: &File) -> io::Result<()> {
        self.note("fsync part");
        part.sync_all()
    }
    fn rename_no_replace(&self, from: &Path, to: &Path) -> io::Result<()> {
        self.note("rename");
        sys::rename_no_replace(from, to)
    }
    fn sync_named(&self, file: &File) -> io::Result<()> {
        self.note("fsync named");
        file.sync_all()
    }
    fn sync_folder(&self, folder: &File) -> io::Result<()> {
        self.note("fsync folder");
        folder.sync_all()
    }
}

#[test]
fn the_order_of_writing_is_that_of_d39() {
    let dir = TestDir::new();
    let (path, bytes) = source_file(&dir, 10_000);
    let spy = Spy::default();
    let target = dir.path().join("out/P1.JPG");
    drop(copy(&spy, &source(&path, bytes.len()), &target).unwrap());
    assert_eq!(
        *spy.0.lock().unwrap(),
        [
            // The `.part` as written.
            "fsync part",
            "time",
            "fsync part",
            "rename",
            "fsync named",
            "fsync folder",
        ]
    );
}

/// A file system without `RENAME_NOREPLACE`, as NFS may be.
struct NoRename {
    /// The error of a hard link, if any, after it happened or not.
    link_says: Option<(i32, bool)>,
}

impl Fs for NoRename {
    fn rename_no_replace(&self, _: &Path, _: &Path) -> io::Result<()> {
        Err(errno(libc::EINVAL))
    }

    fn hard_link(&self, from: &Path, to: &Path) -> io::Result<()> {
        match self.link_says {
            None => fs::hard_link(from, to),
            Some((code, happened)) => {
                if happened {
                    fs::hard_link(from, to)?;
                }
                Err(errno(code))
            }
        }
    }
}

#[test]
fn without_the_rename_a_hard_link_takes_its_place() {
    let dir = TestDir::new();
    let (path, bytes) = source_file(&dir, 10_000);
    let target = dir.path().join("out/P1.JPG");
    let fs_link = NoRename { link_says: None };
    let (part, kept) = copy(&fs_link, &source(&path, bytes.len()), &target).unwrap();
    assert!(kept);
    drop(part);
    assert_eq!(fs::read(&target).unwrap(), bytes);
    assert_eq!(fs::metadata(&target).unwrap().nlink(), 1);
    assert_eq!(names(&dir.path().join("out")), ["P1.JPG"]);
}

#[test]
fn a_hard_link_does_not_overwrite_either() {
    let dir = TestDir::new();
    let (path, bytes) = source_file(&dir, 10_000);
    let target = dir.write("out/P1.JPG", b"what was there");
    let fs_link = NoRename { link_says: None };
    let result = copy(&fs_link, &source(&path, bytes.len()), &target);
    assert!(matches!(result, Err(CopyError::TargetExists)), "{result:?}");
    assert_eq!(fs::read(&target).unwrap(), b"what was there");
    assert_eq!(names(&dir.path().join("out")), ["P1.JPG"]);
}

#[test]
fn a_hard_link_that_says_it_failed_but_happened_counts() {
    let dir = TestDir::new();
    let (path, bytes) = source_file(&dir, 10_000);
    let target = dir.path().join("out/P1.JPG");
    let fs_link = NoRename {
        link_says: Some((libc::EIO, true)),
    };
    drop(copy(&fs_link, &source(&path, bytes.len()), &target).unwrap());
    assert_eq!(fs::read(&target).unwrap(), bytes);
    assert_eq!(names(&dir.path().join("out")), ["P1.JPG"]);
}

#[test]
fn a_hard_link_that_failed_leaves_nothing() {
    let dir = TestDir::new();
    let (path, bytes) = source_file(&dir, 10_000);
    let target = dir.path().join("out/P1.JPG");
    let fs_link = NoRename {
        link_says: Some((libc::EIO, false)),
    };
    let result = copy(&fs_link, &source(&path, bytes.len()), &target);
    assert!(matches!(result, Err(CopyError::Target(_))), "{result:?}");
    assert!(names(&dir.path().join("out")).is_empty());
}

#[test]
fn a_destination_that_keeps_files_passes_the_check() {
    let dir = TestDir::new();
    check_keeps_files(&RealFs, dir.path()).unwrap();
    check_keeps_files(&NoRename { link_says: None }, dir.path()).unwrap();
    assert!(names(dir.path()).is_empty());
}

/// Neither kind of a rename that refuses to replace a file.
struct NeitherWorks;

impl Fs for NeitherWorks {
    fn rename_no_replace(&self, _: &Path, _: &Path) -> io::Result<()> {
        Err(errno(libc::EINVAL))
    }
    fn hard_link(&self, _: &Path, _: &Path) -> io::Result<()> {
        Err(errno(libc::EPERM))
    }
}

/// A rename that ignores the flag and replaces the file.
struct IgnoresTheFlag;

impl Fs for IgnoresTheFlag {
    fn rename_no_replace(&self, from: &Path, to: &Path) -> io::Result<()> {
        fs::rename(from, to)
    }
}

#[test]
fn a_destination_that_cannot_refuse_is_an_error_before_the_start() {
    let dir = TestDir::new();
    let neither = check_keeps_files(&NeitherWorks, dir.path());
    assert!(
        matches!(neither, Err(CopyError::CannotKeepFiles)),
        "{neither:?}"
    );
    assert!(names(dir.path()).is_empty());
    let ignored = check_keeps_files(&IgnoresTheFlag, dir.path());
    assert!(
        matches!(ignored, Err(CopyError::CannotKeepFiles)),
        "{ignored:?}"
    );
    assert!(names(dir.path()).is_empty());
}

/// A folder that cannot be synced, as on some network file systems.
#[derive(Default)]
struct NoFolderSync {
    file_system_synced: Mutex<bool>,
}

impl Fs for NoFolderSync {
    fn sync_folder(&self, _: &File) -> io::Result<()> {
        Err(errno(libc::EINVAL))
    }
    fn sync_file_system(&self, folder: &File) -> io::Result<()> {
        *self.file_system_synced.lock().unwrap() = true;
        sys::syncfs(folder)
    }
}

#[test]
fn a_folder_that_cannot_be_synced_syncs_its_file_system() {
    let dir = TestDir::new();
    let (path, bytes) = source_file(&dir, 1000);
    let fs_sync = NoFolderSync::default();
    let target = dir.path().join("out/P1.JPG");
    drop(copy(&fs_sync, &source(&path, bytes.len()), &target).unwrap());
    assert!(*fs_sync.file_system_synced.lock().unwrap());
}

/// A `fsync` after the name that fails: the file is not to be taken for
/// safe, and what is named stays.
struct NamedSyncFails;

impl Fs for NamedSyncFails {
    fn sync_named(&self, _: &File) -> io::Result<()> {
        Err(errno(libc::EIO))
    }
}

#[test]
fn a_failed_sync_after_the_name_is_an_error_and_keeps_the_file() {
    let dir = TestDir::new();
    let (path, bytes) = source_file(&dir, 1000);
    let target = dir.path().join("out/P1.JPG");
    let result = copy(&NamedSyncFails, &source(&path, bytes.len()), &target);
    assert!(matches!(result, Err(CopyError::Target(_))), "{result:?}");
    assert_eq!(fs::read(&target).unwrap(), bytes);
}

/// The time the file system kept is compared to its resolution.
#[test]
fn a_time_that_was_not_kept_is_said() {
    struct DropsTheTime;
    impl Fs for DropsTheTime {
        fn set_time(&self, _: &File, _: i64) -> io::Result<()> {
            Ok(())
        }
    }
    let dir = TestDir::new();
    let (path, bytes) = source_file(&dir, 1000);
    let target = dir.path().join("out/P1.JPG");
    let (_, kept) = copy(&DropsTheTime, &source(&path, bytes.len()), &target).unwrap();
    assert!(!kept);
}

/// Without the `fsync` after the name.
struct WithoutSyncAfterName;

impl Fs for WithoutSyncAfterName {
    fn sync_named(&self, _: &File) -> io::Result<()> {
        Ok(())
    }
}

/// The content of `path` in a copy of a FAT image, read without mounting.
fn read_from_image(image: &Path, path: &str, out: &Path) -> Option<Vec<u8>> {
    let _ = fs::remove_file(out);
    let status = std::process::Command::new("mcopy")
        .env("MTOOLS_SKIP_CHECK", "1")
        .args(["-n", "-i"])
        .arg(image)
        .arg(format!("::{path}"))
        .arg(out)
        .stderr(std::process::Stdio::null())
        .status()
        .ok()?;
    status.success().then(|| fs::read(out).ok()).flatten()
}

/// `one` under its final name and `two` written after it, both still open.
fn named_then_next<F: Fs>(
    fs: &F,
    one: &Source<'_>,
    two: &Source<'_>,
    parts: &(PathBuf, PathBuf),
    target: &Path,
) -> (Part, Part) {
    let mut buffer = vec![0; CHUNK];
    let part = write_part(fs, one, &parts.0, &mut buffer, &|_| {}).unwrap();
    let mut part = verified(fs, one, part, &mut buffer, &|_| {}).unwrap();
    assert!(part.install(fs, one, target).unwrap());
    let next = write_part(fs, two, &parts.1, &mut buffer, &|_| {}).unwrap();
    (part, next)
}

/// A power cut right after a file got its name, while the next file of
/// the import is being written: the image is copied at that moment, with
/// the first file still open, as nothing else would reach the disk. Run by
/// `build-aux/awaria-fat32.sh`, which mounts the image, with
/// `HARVEST_FAT_OLD_ORDER=1` to leave out the `fsync` after the name.
#[test]
#[ignore = "needs a mounted FAT32 image: build-aux/awaria-fat32.sh"]
fn a_power_cut_after_the_name_leaves_the_file_whole() {
    let folder = PathBuf::from(std::env::var("HARVEST_FAT_DIR").unwrap());
    let image = PathBuf::from(std::env::var("HARVEST_FAT_IMAGE").unwrap());
    let work = PathBuf::from(std::env::var("HARVEST_FAT_WORK").unwrap());
    let old_order = std::env::var_os("HARVEST_FAT_OLD_ORDER").is_some();

    let unique = format!("{:x}", std::process::id() & 0xFFF);
    let first = data(3 * 1024 * 1024 + 17);
    let first_source = work.join(format!("first-{unique}"));
    fs::write(&first_source, &first).unwrap();
    let second = data(2 * 1024 * 1024);
    let second_source = work.join(format!("second-{unique}"));
    fs::write(&second_source, &second).unwrap();

    let name = format!("A{unique}.JPG");
    let target = folder.join(&name);
    // An odd second, which FAT cannot keep: it is 1.1 s off and still kept.
    let one = Source {
        path: &first_source,
        size: first.len() as u64,
        mtime_ns: MTIME + 1_000_000_000,
    };
    let two = Source {
        path: &second_source,
        size: second.len() as u64,
        mtime_ns: MTIME,
    };
    let parts = (
        folder.join(format!(".a{unique}.part")),
        folder.join(format!(".b{unique}.part")),
    );
    // Both stay open while the image is copied.
    let (kept_first, kept_second) = if old_order {
        named_then_next(&WithoutSyncAfterName, &one, &two, &parts, &target)
    } else {
        named_then_next(&RealFs, &one, &two, &parts, &target)
    };

    let snapshot = work.join(format!("snapshot-{unique}.img"));
    fs::copy(&image, &snapshot).unwrap();
    let content = read_from_image(&snapshot, &name, &work.join(format!("out-{unique}")));
    drop(kept_second);
    drop(kept_first);
    let _ = fs::remove_file(&snapshot);
    let _ = fs::remove_file(&target);

    let found = content.as_ref().map(Vec::len);
    assert_eq!(
        found,
        Some(first.len()),
        "after the power cut the file has {found:?} bytes"
    );
    assert_eq!(sum_of(&content.unwrap()), sum_of(&first));
}

/// The probe leaves nothing, and takes no name that is in use.
#[test]
fn the_probe_of_the_size_touches_no_file() {
    let dir = TestDir::new();
    let name = |n: u32| format!(".harvest-probe-{}-size-{n}", std::process::id());
    for n in 0..2 {
        dir.write(&name(n), format!("mine {n}").as_bytes());
    }
    assert!(keeps_large_files(dir.path()).unwrap());
    let left = |dir: &TestDir| {
        let mut left: Vec<String> = fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        left.sort();
        left
    };
    assert_eq!(left(&dir), [name(0), name(1)]);
    for n in 0..2 {
        let mine = fs::read_to_string(dir.path().join(name(n))).unwrap();
        assert_eq!(mine, format!("mine {n}"));
    }
    // With no name to take, nothing is told and nothing taken.
    for n in 2..16 {
        dir.write(&name(n), b"mine");
    }
    let taken = keeps_large_files(dir.path()).unwrap_err();
    assert_eq!(taken.kind(), io::ErrorKind::AlreadyExists);
    assert_eq!(left(&dir).len(), 16);
    assert!(keeps_large_files(&dir.path().join("missing")).is_err());
}

/// The file system of a card tells by the size it takes, whatever its type
/// (`build-aux/na-obrazach.sh`).
#[test]
#[ignore = "needs the image of a card: build-aux/na-obrazach.sh"]
fn a_file_of_4_gib_fits_unless_on_fat_on_an_image() {
    let folder = PathBuf::from(std::env::var("HARVEST_TEST_CARD").unwrap());
    let fat = std::env::var("HARVEST_TEST_CARD_IS").unwrap() == "fat32";
    let before = fs::read_dir(&folder).unwrap().count();
    let free = RealFs.free_space(&folder).unwrap();
    assert_eq!(keeps_large_files(&folder).unwrap(), !fat);
    assert_eq!(fs::read_dir(&folder).unwrap().count(), before);
    assert_eq!(RealFs.free_space(&folder).unwrap(), free);
}

#[test]
fn a_read_past_the_caches_reads_a_file_on_a_disk() {
    let on_disk = Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
    match sys::read_direct(&on_disk) {
        Ok(()) => {}
        // A file system without such reads: the plain read stands in.
        Err(e) if e.raw_os_error() == Some(libc::EINVAL) => {
            read_start(&RealFs, &on_disk).unwrap();
        }
        Err(e) => panic!("{e}"),
    }
    let missing = on_disk.with_file_name("not-there");
    assert!(sys::read_direct(&missing).is_err());
    assert!(read_start(&RealFs, &missing).is_err());
}

#[test]
fn a_new_folder_is_synced_into_its_parent() {
    let dir = TestDir::new();
    let spy = Spy::default();
    make_folder(&spy, &dir.path().join("out/2026/10-25")).unwrap();
    assert!(dir.path().join("out/2026/10-25").is_dir());
    // One for each folder made.
    assert_eq!(*spy.0.lock().unwrap(), ["fsync folder"; 3]);
    let spy = Spy::default();
    make_folder(&spy, &dir.path().join("out/2026/10-26")).unwrap();
    assert_eq!(*spy.0.lock().unwrap(), ["fsync folder"]);
}
