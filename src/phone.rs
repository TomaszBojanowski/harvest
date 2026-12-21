// SPDX-License-Identifier: GPL-3.0-or-later

//! An iPhone on a USB cable (PLAN.md 4.1, D93, D94): GNOME shows it as a
//! camera, `gphoto2://Apple_Inc._iPhone_SERIAL/`, which is never read, and
//! once it trusts the computer mounts the documents of its apps,
//! `afc://UDID:3/`. Its photos come from its files, `afc://UDID/`, which the
//! app mounts itself and reads where gvfs-fuse keeps them.

use std::path::{Path, PathBuf};

/// What starts the gvfs address of the camera of an Apple device, and the
/// folder gvfs-fuse keeps it in.
const CAMERA: &str = "gphoto2://Apple_Inc._";
const CAMERA_FOLDER: &str = "gphoto2:host=Apple_Inc._";

/// The address of the files of the iPhone `udid`, which the app mounts.
pub(crate) fn files_address(udid: &str) -> String {
    format!("afc://{udid}/")
}

/// The UDID and the port of an afc address: no port for the files of the
/// phone, 3 for the documents of its apps.
fn afc(address: &str) -> Option<(&str, Option<&str>)> {
    let host = address.strip_prefix("afc://")?.split('/').next()?;
    let (udid, port) = match host.split_once(':') {
        Some((udid, port)) => (udid, Some(port)),
        None => (host, None),
    };
    is_udid(udid).then_some((udid, port))
}

/// The UDID of the iPhone of a gvfs address: of its camera, its files or
/// the documents of its apps.
pub(crate) fn udid_of_address(address: &str) -> Option<String> {
    udid_of_camera(address).or_else(|| afc(address).map(|(udid, _)| udid.to_owned()))
}

/// The UDID of the iPhone whose files are at the gvfs address `address`.
pub(crate) fn udid_of_files(address: &str) -> Option<String> {
    match afc(address)? {
        (udid, None) => Some(udid.to_owned()),
        (_, Some(_)) => None,
    }
}

/// `address` is that of the documents of the apps of the iPhone `udid`.
pub(crate) fn is_documents_of(address: &str, udid: &str) -> bool {
    afc(address).is_some_and(|(of, port)| port.is_some() && of.eq_ignore_ascii_case(udid))
}

/// `text` has the shape of the UDID of an iPhone: 8 and 16 hexadecimal
/// digits with a dash, or 40 without, unlike the UUID of any file system of
/// a card. An import from a phone keeps it as the UUID of its source (D96).
pub(crate) fn is_udid(text: &str) -> bool {
    let hex = |part: &str| part.bytes().all(|b| b.is_ascii_hexdigit());
    match text.split_once('-') {
        Some((head, tail)) => head.len() == 8 && tail.len() == 16 && hex(head) && hex(tail),
        None => text.len() == 40 && hex(text),
    }
}

/// The UDID of an iPhone from the serial number of its USB device: 24
/// hexadecimal digits are the UDID of an iPhone XS or later without its
/// dash after the eighth, 40 the UDID of an older one as it is.
pub(crate) fn udid_of_serial(serial: &str) -> Option<String> {
    if !serial.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    match serial.len() {
        24 => Some(format!("{}-{}", &serial[..8], &serial[8..])),
        40 => Some(serial.to_owned()),
        _ => None,
    }
}

/// The UDID of the iPhone whose camera is at the gvfs address `address`.
pub(crate) fn udid_of_camera(address: &str) -> Option<String> {
    let host = address.strip_prefix(CAMERA)?;
    let host = host.split('/').next()?;
    udid_of_serial(host.rsplit('_').next()?)
}

/// The UDID of the iPhone whose camera is the folder of gvfs-fuse at `path`,
/// or holds it.
fn udid_of_camera_folder(path: &Path) -> Option<String> {
    path.components().find_map(|part| {
        let host = part.as_os_str().to_str()?.strip_prefix(CAMERA_FOLDER)?;
        udid_of_serial(host.rsplit('_').next()?)
    })
}

/// What the app was opened with, each by its address and its path on this
/// computer: the UDIDs of the iPhones whose camera it was, each once, and the
/// paths of the rest (D100).
pub(crate) fn split_opened(
    files: impl IntoIterator<Item = (String, Option<PathBuf>)>,
) -> (Vec<String>, Vec<PathBuf>) {
    let mut phones: Vec<String> = Vec::new();
    let mut paths = Vec::new();
    for (address, path) in files {
        let camera =
            udid_of_camera(&address).or_else(|| path.as_deref().and_then(udid_of_camera_folder));
        match (camera, path) {
            (Some(udid), _) => {
                if !phones.contains(&udid) {
                    phones.push(udid);
                }
            }
            (None, Some(path)) => paths.push(path),
            (None, None) => {}
        }
    }
    (phones, paths)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SERIAL: &str = "00008110000A1234ABCD801E";
    const UDID: &str = "00008110-000A1234ABCD801E";

    #[test]
    fn the_udid_comes_from_the_serial_number() {
        assert_eq!(udid_of_serial(SERIAL).as_deref(), Some(UDID));
        let old = "0123456789abcdef0123456789abcdef01234567";
        assert_eq!(udid_of_serial(old).as_deref(), Some(old));
        // Neither length, and not hexadecimal.
        assert_eq!(udid_of_serial("00008110000A1234ABCD80"), None);
        assert_eq!(udid_of_serial("00008110000A1234ABCD801G"), None);
    }

    #[test]
    fn the_iphone_of_an_address_is_told_by_its_udid() {
        let camera = format!("gphoto2://Apple_Inc._iPhone_{SERIAL}/store_00010001");
        assert_eq!(udid_of_address(&camera).as_deref(), Some(UDID));
        let documents = format!("afc://{UDID}:3/");
        assert_eq!(udid_of_address(&documents).as_deref(), Some(UDID));
        let files = files_address(UDID);
        assert_eq!(udid_of_address(&files).as_deref(), Some(UDID));
        // Only the files are its files, and only documents its documents.
        assert_eq!(udid_of_files(&files).as_deref(), Some(UDID));
        assert_eq!(udid_of_files(&documents), None);
        assert_eq!(udid_of_files(&camera), None);
        assert!(is_documents_of(&documents, &UDID.to_lowercase()));
        assert!(!is_documents_of(&files, UDID));
        assert!(!is_documents_of(&documents, "00008110-000A1234ABCD8000"));
        // Not an iPhone.
        assert_eq!(
            udid_of_address("gphoto2://Canon_Inc._Canon_EOS_R6_0123/"),
            None
        );
        assert_eq!(udid_of_address("afc://LUMIX/"), None);
        assert_eq!(udid_of_address("file:///run/media/ala/LUMIX"), None);
    }

    #[test]
    fn a_udid_is_no_uuid_of_a_card() {
        assert!(is_udid(UDID));
        assert!(is_udid("0123456789abcdef0123456789abcdef01234567"));
        for uuid in [
            "1234-ABCD",
            "4d6e2f6a-1c1b-4c3e-9f7a-2b1d0c9e8f70",
            "64F2-1A3B",
        ] {
            assert!(!is_udid(uuid), "{uuid}");
        }
    }

    #[test]
    fn the_camera_of_an_iphone_is_never_opened_as_a_folder() {
        let camera = format!("/run/user/1000/gvfs/gphoto2:host=Apple_Inc._iPhone_{SERIAL}");
        let canon = "/run/user/1000/gvfs/gphoto2:host=Canon_Inc._Canon_EOS_R6_0123";
        let opened = [
            // As GNOME starts the app for the camera.
            (
                format!("gphoto2://Apple_Inc._iPhone_{SERIAL}/"),
                Some(PathBuf::from(&camera)),
            ),
            // A folder of it from Files.
            (
                format!("file://{camera}/store_00010001/DCIM"),
                Some(PathBuf::from(format!("{camera}/store_00010001/DCIM"))),
            ),
            // Without gvfs-fuse.
            (format!("gphoto2://Apple_Inc._iPhone_{SERIAL}/"), None),
            (
                "file:///run/media/ala/LUMIX".to_owned(),
                Some(PathBuf::from("/run/media/ala/LUMIX")),
            ),
            (
                "gphoto2://Canon_Inc._Canon_EOS_R6_0123/".to_owned(),
                Some(PathBuf::from(canon)),
            ),
        ];
        let (phones, paths) = split_opened(opened);
        assert_eq!(phones, [UDID]);
        assert_eq!(
            paths,
            [PathBuf::from("/run/media/ala/LUMIX"), PathBuf::from(canon)]
        );
    }
}
