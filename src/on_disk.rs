// SPDX-License-Identifier: GPL-3.0-or-later

//! The photos and videos on disk (PLAN.md 4.7, D46): the copies of earlier
//! imports and what other programs put in the folders of photos, each with
//! the key of its shot, so that a scan of a card tells the shots imported
//! already without reading whole files.
//!
//! The key is a judgement, not a proof: a file known by its key never
//! counts for the deletion gate, only the sums read in an import do (D47).

use std::fs::Metadata;
use std::os::unix::fs::MetadataExt;

use crate::dates::LocalTime;
use crate::scan::Kind;

/// When a file was modified, in nanoseconds since 1970, as the table of the
/// photos on disk keeps it.
pub fn mtime_ns(meta: &Metadata) -> Option<i64> {
    meta.mtime()
        .checked_mul(1_000_000_000)?
        .checked_add(meta.mtime_nsec())
}

/// The key of the shot of a file: its kind and size, and the time it has
/// of its own — EXIF `DateTimeOriginal` with its fraction and the camera
/// of a photo, the `mvhd` time of a video in seconds since 1970 in UTC, so
/// that it does not depend on the time zone of the computer. A file with
/// no time of its own has no key.
pub fn key(
    kind: Kind,
    size: u64,
    exif: Option<&LocalTime>,
    camera: Option<&str>,
    created: Option<i64>,
) -> Option<String> {
    match kind {
        Kind::Photo | Kind::Raw => {
            let kind = if kind == Kind::Raw { "raw" } else { "photo" };
            Some(format!(
                "{kind} {size} {} {}",
                exif?.iso(),
                camera.unwrap_or("")
            ))
        }
        Kind::Video => Some(format!("video {size} {}", created?)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_has_the_kind_the_size_and_the_own_time_of_a_file() {
        let time = LocalTime::from_exif("2026:10:07 20:03:04", Some("832")).unwrap();
        assert_eq!(
            key(Kind::Photo, 4012, Some(&time), Some("DC-S5M2"), None).as_deref(),
            Some("photo 4012 2026-10-07 20:03:04.832 DC-S5M2")
        );
        assert_eq!(
            key(Kind::Raw, 4012, Some(&time), None, None).as_deref(),
            Some("raw 4012 2026-10-07 20:03:04.832 ")
        );
        assert_eq!(key(Kind::Photo, 4012, None, Some("DC-S5M2"), None), None);
        assert_eq!(
            key(Kind::Video, 9000, None, None, Some(1_791_538_633)).as_deref(),
            Some("video 9000 1791538633")
        );
        assert_eq!(key(Kind::Video, 9000, Some(&time), None, None), None);
    }
}
