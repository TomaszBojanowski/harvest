// SPDX-License-Identifier: GPL-3.0-or-later

//! Where a build for tests or for debugging may delete or rename files: in
//! `~/.cache/harvest/`, also given by the document portal to a sandbox, on
//! the loop device or the FUSE mount (fuse2fs) of an image that is there,
//! and in the folder of a test of the same process. No test and no mistake
//! touches the photos or a card of the person.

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

/// The file system of `folder` is on a loop device or a FUSE mount whose
/// image is in `base`.
fn is_image_under(base: &Path, folder: &File) -> io::Result<bool> {
    let device = folder.metadata()?.dev();
    let backing = format!(
        "/sys/dev/block/{}:{}/loop/backing_file",
        libc::major(device),
        libc::minor(device)
    );
    let image = match fs::read_to_string(backing) {
        Ok(image) => PathBuf::from(image.trim_end()),
        Err(_) => {
            // Unreadable mounts show no image of a FUSE mount: the build
            // then refuses, which is the safe side.
            let mounts = fs::read_to_string("/proc/self/mountinfo").unwrap_or_default();
            let Some(image) = fuse_image(&mounts, device) else {
                return Ok(false);
            };
            image
        }
    };
    Ok(is_image_in(base, &image))
}

/// `image` is a file in `base` by its real path. A path that is not
/// absolute names no image: FUSE mounts such as the document portal's
/// have a mere word as their source.
fn is_image_in(base: &Path, image: &Path) -> bool {
    let real = |path: &Path| path.canonicalize().ok();
    match (real(image), real(base)) {
        (Some(real), Some(base)) => image.is_absolute() && real.is_file() && real.starts_with(base),
        _ => false,
    }
}

/// What `mountinfo` (as `/proc/self/mountinfo` has it) names as the source
/// of the FUSE mount of `device`: the image that fuse2fs mounted.
fn fuse_image(mountinfo: &str, device: u64) -> Option<PathBuf> {
    let id = format!("{}:{}", libc::major(device), libc::minor(device));
    mountinfo.lines().find_map(|line| {
        let (mount, rest) = line.split_once(" - ")?;
        let mut rest = rest.split(' ');
        let (kind, source) = (rest.next()?, rest.next()?);
        (mount.split(' ').nth(2) == Some(id.as_str())
            && (kind == "fuse" || kind.starts_with("fuse.")))
        .then(|| PathBuf::from(unescape(source)))
    })
}

/// A field of `mountinfo`, whose space, tab, newline and backslash are
/// written in octal (`\040`).
fn unescape(field: &str) -> String {
    let mut out = Vec::new();
    let bytes = field.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let code = bytes
            .get(i + 1..i + 4)
            .and_then(|d| std::str::from_utf8(d).ok())
            .and_then(|d| u8::from_str_radix(d, 8).ok());
        match (bytes[i], code) {
            (b'\\', Some(code)) => {
                out.push(code);
                i += 4;
            }
            (byte, _) => {
                out.push(byte);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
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
    fn the_image_of_a_fuse_mount_is_its_source() {
        let mounts = "\
22 1 0:21 / /proc rw,nosuid - proc proc rw
904 900 0:88 / /run/media/ala/LUMIX rw - fuse.ext4 /home/ala/.cache/harvest/a\\040b.img rw
905 900 0:89 / /run/media/ala/CARD rw - exfat /dev/sdb1 rw
906 900 8:17 / /run/media/ala/OTHER rw - fuse.exfat /dev/sdb2 rw
";
        let device = |major, minor| libc::makedev(major, minor);
        assert_eq!(
            fuse_image(mounts, device(0, 88)),
            Some(PathBuf::from("/home/ala/.cache/harvest/a b.img"))
        );
        // Not FUSE, and of another device.
        assert_eq!(fuse_image(mounts, device(0, 89)), None);
        assert_eq!(fuse_image(mounts, device(0, 90)), None);
        // A card through FUSE names its device, which is no image in the cache.
        assert_eq!(
            fuse_image(mounts, device(8, 17)),
            Some(PathBuf::from("/dev/sdb2"))
        );
    }

    #[test]
    fn an_image_is_a_file_in_the_folder_by_its_real_path() {
        let dir = TestDir::new();
        dir.write("cache/card.img", b"image");
        dir.write("cache/folder/card.img", b"image");
        dir.write("outside/card.img", b"image");
        let cache = dir.path().join("cache");
        assert!(is_image_in(&cache, &cache.join("card.img")));
        assert!(is_image_in(&cache, &cache.join("folder/card.img")));
        assert!(!is_image_in(&cache, &dir.path().join("outside/card.img")));
        assert!(!is_image_in(&cache, &cache.join("../outside/card.img")));
        assert!(!is_image_in(&cache, &cache.join("folder")));
        assert!(!is_image_in(&cache, &cache.join("missing.img")));
        assert!(!is_image_in(&cache, Path::new("/dev/null")));
        // A link in the folder to an image outside it.
        let link = cache.join("link.img");
        std::os::unix::fs::symlink(dir.path().join("outside/card.img"), &link).unwrap();
        assert!(!is_image_in(&cache, &link));
    }

    /// A path that is not absolute would be taken from the folder the app
    /// runs in.
    #[test]
    fn a_word_is_no_image() {
        let here = std::env::current_dir().unwrap();
        let file = fs::read_dir(&here)
            .unwrap()
            .flatten()
            .find(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
            .expect("a file where the tests run")
            .file_name();
        assert!(!is_image_in(&here, Path::new(&file)));
    }

    /// A card, through the kernel or through FUSE, and the other FUSE mounts
    /// of a desktop name no image in the cache.
    #[test]
    fn no_card_is_an_image_in_the_cache() {
        let dir = TestDir::new();
        let cache = dir.path().join("cache");
        fs::create_dir(&cache).unwrap();
        let mounts = format!(
            "\
901 900 8:17 / /run/media/ala/LUMIX rw - vfat /dev/sdb1 rw
902 900 8:18 / /run/media/ala/CARD rw - exfat /dev/sdb2 rw
903 900 8:19 / /run/media/ala/FUSEBLK rw - fuseblk /dev/sdb3 rw
904 900 0:91 / /run/media/ala/FUSE rw - fuse.exfat /dev/sdb4 rw
905 900 0:92 / /run/user/1000/doc rw - fuse.portal portal rw
906 900 0:93 / /run/user/1000/gvfs rw - fuse.gvfsd-fuse gvfsd-fuse rw
907 900 0:94 / /run/media/ala/IMAGE rw - fuse.fuse2fs {} rw
",
            cache.join("card.img").display()
        );
        let device = |major, minor| libc::makedev(major, minor);
        for device in [
            device(8, 17),
            device(8, 18),
            device(8, 19),
            device(0, 91),
            device(0, 92),
            device(0, 93),
        ] {
            let image = fuse_image(&mounts, device);
            assert!(
                image
                    .as_deref()
                    .is_none_or(|image| !is_image_in(&cache, image)),
                "{image:?}"
            );
        }
        // The image as it is mounted for the frames of the website, once it
        // is there.
        let image = fuse_image(&mounts, device(0, 94)).unwrap();
        assert!(!is_image_in(&cache, &image));
        dir.write("cache/card.img", b"image");
        assert!(is_image_in(&cache, &image));
    }

    #[test]
    fn a_folder_on_a_disk_is_not_on_an_image() {
        let dir = TestDir::new();
        let opened = File::open(dir.path()).unwrap();
        assert!(!is_image_under(dir.path(), &opened).unwrap());
    }
}
