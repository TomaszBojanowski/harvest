// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use crate::testutil::{Elsewhere, TestDir};

/// The photos of the person are out of reach of a test and of a debug build,
/// by any path to them.
#[test]
fn nothing_is_renamed_outside_of_the_cache_and_of_the_tests() {
    let elsewhere = Elsewhere::new();
    let dir = TestDir::new();
    let link = dir.path().join("photos");
    std::os::unix::fs::symlink(&elsewhere.0, &link).unwrap();
    let home = gtk::glib::home_dir();
    let pictures = gtk::glib::user_special_dir(gtk::glib::UserDirectory::Pictures);
    let mut places = vec![
        elsewhere.0.clone(),
        elsewhere.0.join("DCIM"),
        link.join("DCIM"),
        dir.path().join("..").join(elsewhere.0.file_name().unwrap()),
        PathBuf::from("/"),
        PathBuf::from("/run"),
        std::env::temp_dir(),
        home.join(".cache"),
        home,
    ];
    places.extend(pictures);
    for place in places {
        let refused = Place::open(&place).err().map(|e| e.kind());
        // A folder that this computer does not have is refused too.
        let kinds = [io::ErrorKind::PermissionDenied, io::ErrorKind::NotFound];
        assert!(
            refused.is_some_and(|kind| kinds.contains(&kind)),
            "{} can be renamed in: {refused:?}",
            place.display()
        );
    }
    assert!(Place::open(&link).is_err());
    assert!(elsewhere.0.join("DCIM/P1.JPG").exists());
}

#[test]
fn files_of_a_test_can_be_renamed() {
    let dir = TestDir::new();
    dir.write("photos/P1.JPG", b"photo");
    let place = Place::open(&dir.path().join("photos")).unwrap();
    assert_eq!(place.path, dir.path().join("photos"));
    assert_eq!(place.device, place.folder.metadata().unwrap().dev());
    // Not by a link to them.
    let link = dir.path().join("link");
    std::os::unix::fs::symlink(dir.path().join("photos"), &link).unwrap();
    assert!(Place::open(&link).is_err());
}
