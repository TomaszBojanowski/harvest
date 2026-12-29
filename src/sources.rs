// SPDX-License-Identifier: GPL-3.0-or-later

//! The places photos are imported from: camera cards and iPhones found
//! through GIO, and folders chosen by the user (PLAN.md 4.1).

use std::path::{Path, PathBuf};

use gtk::gio;
use gtk::prelude::*;

use crate::portal;

#[derive(Clone, Debug)]
pub(crate) enum SourceKind {
    /// A mounted volume with a `DCIM` folder at its root: a card, or the
    /// files of an iPhone (D93).
    Card(gio::Mount),
    /// A folder chosen by the user.
    Folder,
}

#[derive(Clone, Debug)]
pub(crate) struct Source {
    pub(crate) kind: SourceKind,
    /// The folder the files are read from: the root of the card, or the
    /// chosen folder.
    pub(crate) path: PathBuf,
    /// The label of the card, or the name of the folder.
    pub(crate) name: String,
    /// The UDID of an iPhone, whose files the mount is.
    pub(crate) phone: Option<String>,
}

impl Source {
    pub(crate) fn card(mount: gio::Mount, path: PathBuf) -> Self {
        let name = mount.name().to_string();
        Self {
            kind: SourceKind::Card(mount),
            path,
            name,
            phone: None,
        }
    }

    /// The files of the iPhone `udid`, mounted at `path` by gvfs-fuse.
    pub(crate) fn phone(mount: gio::Mount, path: PathBuf, udid: String) -> Self {
        Self {
            phone: Some(udid),
            ..Self::card(mount, path)
        }
    }

    pub(crate) fn folder(path: PathBuf) -> Self {
        let name = path.file_name().map_or_else(
            || path.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        );
        Self {
            kind: SourceKind::Folder,
            path,
            name,
            phone: None,
        }
    }

    pub(crate) fn is_card(&self) -> bool {
        matches!(self.kind, SourceKind::Card(_))
    }

    pub(crate) fn is_phone(&self) -> bool {
        self.phone.is_some()
    }

    /// Its files may change while it is there: a phone takes photos while it
    /// is plugged in, a card is in the reader.
    pub(crate) fn may_change(&self) -> bool {
        !self.is_card() || self.is_phone()
    }

    /// The folder scanned for photos and videos: `DCIM` on a card, the
    /// chosen folder itself.
    pub(crate) fn scan_root(&self) -> PathBuf {
        match self.kind {
            SourceKind::Card(_) => self.path.join("DCIM"),
            SourceKind::Folder => self.path.clone(),
        }
    }

    /// The UUID of the volume of a card, the UDID of an iPhone (D96); a
    /// folder has none.
    pub(crate) fn uuid(&self) -> Option<String> {
        if let Some(udid) = &self.phone {
            return Some(udid.clone());
        }
        let mount = self.mount()?;
        mount
            .uuid()
            .or_else(|| mount.volume().and_then(|v| v.uuid()))
            .map(|uuid| uuid.to_string())
    }

    pub(crate) fn mount(&self) -> Option<&gio::Mount> {
        match &self.kind {
            SourceKind::Card(mount) => Some(mount),
            SourceKind::Folder => None,
        }
    }
}

/// `path` for people, as it is on the computer: `~/Obrazy` for a folder in
/// `home`, `~` for `home` itself.
pub(crate) fn display_path(path: &Path, home: &Path) -> String {
    let path = portal::host_path(path);
    match path.strip_prefix(home) {
        Ok(rest) if rest.as_os_str().is_empty() => "~".to_owned(),
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => path.display().to_string(),
    }
}

/// The destination folder of the `destination-folder` setting: empty
/// means the pictures folder of the user, and a leading `~/` stands for
/// `home`.
pub(crate) fn destination_folder(setting: &str, home: &Path, pictures: Option<PathBuf>) -> PathBuf {
    if setting.is_empty() {
        return pictures.unwrap_or_else(|| home.join("Pictures"));
    }
    if setting == "~" {
        return home.to_owned();
    }
    match setting.strip_prefix("~/") {
        Some(rest) => home.join(rest),
        None => PathBuf::from(setting),
    }
}

/// Where cards and folders go in a list of `cards` cards followed by
/// `folders` folders: a new card after the other cards, a new folder at
/// the end.
pub(crate) fn insert_position(is_card: bool, cards: usize, folders: usize) -> usize {
    if is_card { cards } else { cards + folders }
}

/// `folders` with `folder` at the end, or `None` when it is there already.
pub(crate) fn folder_added(folders: &[String], folder: &str) -> Option<Vec<String>> {
    if folders.iter().any(|f| f == folder) {
        return None;
    }
    let mut folders = folders.to_vec();
    folders.push(folder.to_owned());
    Some(folders)
}

/// `folders` without `folder`, or `None` when it was not there.
pub(crate) fn folder_removed(folders: &[String], folder: &str) -> Option<Vec<String>> {
    let left: Vec<String> = folders.iter().filter(|f| *f != folder).cloned().collect();
    (left.len() != folders.len()).then_some(left)
}

/// Which of the sources left is shown after the one at `removed` goes
/// away from a list of `len` sources: the one that takes its place, or
/// the one before it when it was the last.
pub(crate) fn next_after_removal(len: usize, removed: usize) -> Option<usize> {
    let left = len.checked_sub(1)?;
    if left == 0 {
        None
    } else {
        Some(removed.min(left - 1))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_in_home_start_with_a_tilde() {
        let home = Path::new("/home/ala");
        assert_eq!(
            display_path(Path::new("/home/ala/Obrazy"), home),
            "~/Obrazy"
        );
        assert_eq!(display_path(Path::new("/home/ala"), home), "~");
        assert_eq!(
            display_path(Path::new("/run/media/ala/LUMIX"), home),
            "/run/media/ala/LUMIX"
        );
        // Not a folder in home, only a name that starts the same.
        assert_eq!(display_path(Path::new("/home/alan"), home), "/home/alan");
    }

    #[test]
    fn the_destination_defaults_to_the_pictures_folder() {
        let home = Path::new("/home/ala");
        let pictures = PathBuf::from("/home/ala/Obrazy");
        assert_eq!(
            destination_folder("", home, Some(pictures.clone())),
            pictures
        );
        assert_eq!(destination_folder("", home, None), home.join("Pictures"));
        assert_eq!(
            destination_folder("~/Zdjęcia", home, None),
            home.join("Zdjęcia")
        );
        assert_eq!(destination_folder("~", home, None), home);
        assert_eq!(
            destination_folder("/mnt/nas", home, None),
            PathBuf::from("/mnt/nas")
        );
    }

    #[test]
    fn a_folder_is_named_after_its_last_component() {
        assert_eq!(Source::folder(PathBuf::from("/home/ala/Hel")).name, "Hel");
        assert_eq!(Source::folder(PathBuf::from("/")).name, "/");
    }

    #[test]
    fn cards_come_before_folders() {
        // Two cards and one folder: a card goes third, a folder fourth.
        assert_eq!(insert_position(true, 2, 1), 2);
        assert_eq!(insert_position(false, 2, 1), 3);
        assert_eq!(insert_position(true, 0, 0), 0);
    }

    #[test]
    fn a_folder_is_remembered_once() {
        let folders = vec!["/a".to_owned(), "/b".to_owned()];
        assert_eq!(
            folder_added(&folders, "/c"),
            Some(vec!["/a".to_owned(), "/b".to_owned(), "/c".to_owned()])
        );
        assert_eq!(folder_added(&folders, "/b"), None);
        assert_eq!(folder_removed(&folders, "/a"), Some(vec!["/b".to_owned()]));
        assert_eq!(folder_removed(&folders, "/c"), None);
    }

    #[test]
    fn the_next_source_takes_the_place_of_a_removed_one() {
        assert_eq!(next_after_removal(1, 0), None);
        assert_eq!(next_after_removal(3, 0), Some(0));
        assert_eq!(next_after_removal(3, 1), Some(1));
        assert_eq!(next_after_removal(3, 2), Some(1));
        assert_eq!(next_after_removal(0, 0), None);
    }
}
