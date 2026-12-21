// SPDX-License-Identifier: GPL-3.0-or-later

//! The folders a person chose for the app in a sandbox. The portal gives
//! them under a mount of its own, `…/doc/ID/NAME`, and the app reads and
//! writes there; a person is shown the path they have on the computer.

#![allow(
    unsafe_code,
    reason = "reading an extended attribute has no safe wrapper in std"
)]

use std::ffi::{CString, OsString};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Component, Path, PathBuf};

use gtk::glib;

/// The app runs in the sandbox of its Flatpak.
pub(crate) fn in_flatpak() -> bool {
    Path::new("/.flatpak-info").exists()
}

/// Where a sandbox has the mount of the portal, besides `doc` in the runtime
/// folder of the person.
const IN_SANDBOX: &str = "/run/flatpak/doc";
/// The attribute in which the portal says the path on the computer.
const HOST_PATH: &str = "user.document-portal.host-path";

/// `path` as it is on the computer, for a person to read; any path but one
/// of the portal stays as it is.
pub(crate) fn host_path(path: &Path) -> PathBuf {
    let mounts = [glib::user_runtime_dir().join("doc"), IN_SANDBOX.into()];
    host_path_under(&mounts, path, attribute)
}

fn host_path_under(
    mounts: &[PathBuf],
    path: &Path,
    attribute: impl Fn(&Path) -> Option<PathBuf>,
) -> PathBuf {
    let Some((mount, inside)) = mounts
        .iter()
        .find_map(|mount| Some((mount, path.strip_prefix(mount).ok()?)))
    else {
        return path.to_owned();
    };
    let mut parts = inside.components();
    let (Some(id), Some(name @ Component::Normal(_))) = (parts.next(), parts.next()) else {
        return path.to_owned();
    };
    // What is in the folder may not be there yet, or any more.
    let rest = parts.as_path();
    let folder = attribute(&mount.join(id).join(name));
    // A folder the portal does not know any more: its name says most.
    let folder = folder.unwrap_or_else(|| PathBuf::from(name.as_os_str()));
    if rest.as_os_str().is_empty() {
        folder
    } else {
        folder.join(rest)
    }
}

/// What the portal says of `path`.
fn attribute(path: &Path) -> Option<PathBuf> {
    let path = CString::new(path.as_os_str().as_bytes()).ok()?;
    let name = CString::new(HOST_PATH).ok()?;
    let mut value = vec![0_u8; libc::PATH_MAX as usize];
    // SAFETY: both strings end with NUL, and the buffer has the size given.
    let length = unsafe {
        libc::getxattr(
            path.as_ptr(),
            name.as_ptr(),
            value.as_mut_ptr().cast(),
            value.len(),
        )
    };
    value.truncate(usize::try_from(length).ok()?);
    (!value.is_empty()).then(|| OsString::from_vec(value).into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TestDir;

    /// A path of the portal is shown as it is on the computer, with what is
    /// in the folder; any other path stays.
    #[test]
    fn a_path_of_the_portal_is_shown_as_on_the_computer() {
        let mounts = [PathBuf::from("/run/user/7/doc"), IN_SANDBOX.into()];
        let shown = |path: &str| {
            let known = |asked: &Path| {
                let portal = ["/run/user/7/doc/ab12/nas", "/run/flatpak/doc/ab12/nas"];
                portal
                    .iter()
                    .any(|p| Path::new(p) == asked)
                    .then(|| PathBuf::from("/home/ala/nas"))
            };
            host_path_under(&mounts, Path::new(path), known)
        };
        let same = |path: &str| assert_eq!(shown(path), PathBuf::from(path));
        same("/home/ala/Obrazy");
        same("/run/media/ala/LUMIX/DCIM");
        same("/run/user/7/doc");
        same("/run/user/7/doc/ab12");
        same("/run/user/7/docs/ab12/nas");
        for portal in ["/run/user/7/doc", IN_SANDBOX] {
            let folder = format!("{portal}/ab12/nas");
            assert_eq!(shown(&folder), PathBuf::from("/home/ala/nas"));
            let copy = format!("{folder}/2026/P1.JPG");
            assert_eq!(shown(&copy), PathBuf::from("/home/ala/nas/2026/P1.JPG"));
        }
        // One the portal forgot.
        assert_eq!(
            shown("/run/user/7/doc/old/dysk/2026"),
            PathBuf::from("dysk/2026")
        );
    }

    /// What the portal would say is read from the file system.
    #[test]
    fn an_attribute_is_read_whole() {
        let dir = TestDir::new();
        assert_eq!(attribute(dir.path()), None);
        assert_eq!(attribute(&dir.path().join("missing")), None);
        let path = CString::new(dir.path().as_os_str().as_bytes()).unwrap();
        let name = CString::new(HOST_PATH).unwrap();
        let value = "/home/ala/Zdjęcia z NAS-a";
        // SAFETY: the strings end with NUL, and the value has its length.
        let set = unsafe {
            libc::setxattr(
                path.as_ptr(),
                name.as_ptr(),
                value.as_ptr().cast(),
                value.len(),
                0,
            )
        };
        assert_eq!(set, 0, "the folder of the tests keeps attributes");
        assert_eq!(attribute(dir.path()), Some(PathBuf::from(value)));
        let mount = dir.path().parent().unwrap().parent().unwrap().to_owned();
        assert_eq!(
            host_path_under(&[mount], &dir.path().join("a.JPG"), attribute),
            Path::new(value).join("a.JPG")
        );
    }

    /// With a document portal of its own (`tests/portal.sh`): the folder is
    /// used by the path of the portal, and shown by its own.
    #[test]
    #[ignore = "needs a document portal: tests/portal.sh"]
    fn a_folder_of_a_document_portal_is_used_there_and_shown_by_its_own_path() {
        let var = |name: &str| PathBuf::from(std::env::var_os(name).expect(name));
        let (chosen, own) = (
            var("HARVEST_TEST_PORTAL_FOLDER"),
            var("HARVEST_TEST_FOLDER"),
        );
        assert_ne!(chosen, own);
        assert_eq!(host_path(&chosen), own);
        assert_eq!(host_path(&own), own);
        let copy = chosen.join("2026/P1.JPG");
        std::fs::create_dir(chosen.join("2026")).unwrap();
        std::fs::write(&copy, b"photo").unwrap();
        assert_eq!(host_path(&copy), own.join("2026/P1.JPG"));
        assert_eq!(std::fs::read(own.join("2026/P1.JPG")).unwrap(), b"photo");
        let home = glib::home_dir();
        assert_eq!(
            crate::sources::display_path(&copy, &home),
            crate::sources::display_path(&own.join("2026/P1.JPG"), &home)
        );
        // Outside `~/.cache/harvest/` a folder of the portal is not for tests.
        let opened = std::fs::File::open(&chosen).unwrap();
        assert!(!crate::guard::is_for_tests(&chosen, &opened).unwrap());
    }
}
