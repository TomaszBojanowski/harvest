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
        let refused = match Place::open(&place) {
            Err(CannotOpen::Io(e)) => Some(e.kind()),
            _ => None,
        };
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

#[test]
fn no_file_of_a_card_is_renamed() {
    let dir = TestDir::new();
    dir.write("card/DCIM/100/P1.JPG", b"photo");
    dir.write("photos/a/P1.JPG", b"photo");
    dir.write("photos/DCIM.txt", b"text");
    assert!(is_card(&dir.path().join("card")));
    assert!(!is_card(&dir.path().join("photos")));
    assert!(!is_card(&dir.path().join("photos/a")));
    dir.write("file/DCIM", b"no folder");
    assert!(!is_card(&dir.path().join("file")));
    // The medium is the folder nearest to the root on its file system.
    let photos = dir.path().join("photos/a");
    let device = std::fs::metadata(&photos).unwrap().dev();
    let found = medium(&photos, device);
    assert_eq!(std::fs::metadata(found).unwrap().dev(), device);
    assert!(photos.starts_with(found));
    if let Some(above) = found.parent() {
        assert_ne!(std::fs::metadata(above).unwrap().dev(), device);
    }
    // A folder of another file system is no part of this one.
    assert_eq!(
        medium(Path::new("/proc/self"), device),
        Path::new("/proc/self")
    );
}

#[test]
fn letters_are_tried_on_the_files_that_are_there() {
    let dir = TestDir::new();
    dir.write("photos/P1.JPG", b"photo");
    dir.write("photos/2026-03-05", b"no letters");
    dir.write("photos/a.JPG", b"photo");
    dir.write("photos/A.jpg", b"another");
    let place = Place::open(&dir.path().join("photos")).unwrap();
    let folder = place.folder(Path::new("")).unwrap();
    let ignores = |names: &[&str]| {
        let names: Vec<String> = names.iter().map(|n| (*n).to_owned()).collect();
        folder.ignores_case(&names).unwrap()
    };
    assert!(!ignores(&["P1.JPG"]));
    assert!(!ignores(&["2026-03-05", "missing.JPG", "a.JPG", "A.jpg"]));
    assert!(!ignores(&["a.JPG"]));
    assert!(!ignores(&[]));
    // The file itself under the other name, as such a file system has it.
    std::fs::hard_link(
        dir.path().join("photos/P1.JPG"),
        dir.path().join("photos/p1.jpg"),
    )
    .unwrap();
    assert!(ignores(&["2026-03-05", "P1.JPG"]));
    // That name is one of the files: it tells nothing.
    assert!(!ignores(&["P1.JPG", "p1.jpg"]));
    let names = std::fs::read_dir(dir.path().join("photos"))
        .unwrap()
        .count();
    assert_eq!(names, 5, "nothing was written");
}
