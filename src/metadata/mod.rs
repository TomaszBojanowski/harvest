// SPDX-License-Identifier: GPL-3.0-or-later

//! The metadata of photos, read through gexiv2 0.16 with the binding of
//! Kadr (PLAN.md 3), cut down to reading: Harvest never writes into a file
//! from the card (PLAN.md 1.1).

mod ffi;
mod gexiv2;
pub mod head;

use std::path::Path;

pub use gexiv2::{Error, Metadata, init};

use crate::dates::LocalTime;

/// When the photo at `path` was taken, from EXIF `DateTimeOriginal` and
/// `SubSecTimeOriginal`. `None` when the file has no such date, or cannot
/// be read.
pub fn date_taken(path: &Path) -> Option<LocalTime> {
    let metadata = open(path)?;
    let datetime = metadata.tag_string("Exif.Photo.DateTimeOriginal").ok()??;
    let subsec = metadata
        .tag_string("Exif.Photo.SubSecTimeOriginal")
        .ok()
        .flatten();
    LocalTime::from_exif(&datetime, subsec.as_deref())
}

/// The metadata of the file at `path`. From a JPEG or an RW2 only its
/// metadata segments are read (see `head`); anything else, or a file those
/// segments cannot be found in, is left to Exiv2.
fn open(path: &Path) -> Option<Metadata> {
    let segments = (|| {
        let file = head::open(path)?;
        let len = file.metadata()?.len();
        match head::rw2_jpeg(&file)? {
            Some((start, end)) => head::jpeg_segments(&file, start, end.min(len)),
            None => head::jpeg_segments(&file, 0, len),
        }
    })();
    match segments {
        Ok(Some(segments)) => Metadata::open_buf(&segments).ok(),
        _ => Metadata::open_path(path).ok(),
    }
}

#[cfg(test)]
pub mod tests {
    use std::fs;

    use super::*;

    /// A JPEG with nothing but EXIF `DateTimeOriginal` (and
    /// `SubSecTimeOriginal` when given): a little-endian TIFF with IFD0
    /// pointing to the Exif IFD.
    pub fn exif_jpeg(datetime: &str, subsec: Option<&str>) -> Vec<u8> {
        fn entry(tiff: &mut Vec<u8>, tag: u16, kind: u16, count: u32, value: [u8; 4]) {
            tiff.extend_from_slice(&tag.to_le_bytes());
            tiff.extend_from_slice(&kind.to_le_bytes());
            tiff.extend_from_slice(&count.to_le_bytes());
            tiff.extend_from_slice(&value);
        }
        const ASCII: u16 = 2;
        const LONG: u16 = 4;
        let subsec = subsec.map(|s| format!("{s}\0"));
        let exif_entries = 1 + u16::from(subsec.is_some());
        let exif_ifd = 8 + 2 + 12 + 4;
        let data = exif_ifd + 2 + 12 * u32::from(exif_entries) + 4;

        let mut tiff = b"II\x2a\0\x08\0\0\0".to_vec();
        tiff.extend_from_slice(&1u16.to_le_bytes());
        entry(&mut tiff, 0x8769, LONG, 1, exif_ifd.to_le_bytes());
        tiff.extend_from_slice(&0u32.to_le_bytes());

        tiff.extend_from_slice(&exif_entries.to_le_bytes());
        entry(&mut tiff, 0x9003, ASCII, 20, data.to_le_bytes());
        if let Some(subsec) = &subsec {
            // At most four bytes: inside the entry.
            let mut value = [0; 4];
            value[..subsec.len()].copy_from_slice(subsec.as_bytes());
            entry(&mut tiff, 0x9291, ASCII, subsec.len() as u32, value);
        }
        tiff.extend_from_slice(&0u32.to_le_bytes());
        tiff.extend_from_slice(datetime.as_bytes());
        tiff.push(0);

        let mut app1 = b"Exif\0\0".to_vec();
        app1.extend_from_slice(&tiff);
        let mut jpeg = vec![0xFF, 0xD8, 0xFF, 0xE1];
        jpeg.extend_from_slice(&((app1.len() + 2) as u16).to_be_bytes());
        jpeg.extend_from_slice(&app1);
        jpeg.extend_from_slice(&[0xFF, 0xD9]);
        jpeg
    }

    #[test]
    fn the_date_comes_from_exif() {
        if let Err(e) = init() {
            crate::test_env::skip("the_date_comes_from_exif", &e.to_string());
            return;
        }
        let dir = std::env::temp_dir().join(format!("harvest-exif-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let with = dir.join("P1034577.JPG");
        fs::write(&with, exif_jpeg("2026:10:07 20:03:04", Some("832"))).unwrap();
        let without = dir.join("P1034578.JPG");
        fs::write(&without, exif_jpeg("2026:10:07 20:03:05", None)).unwrap();
        let broken = dir.join("broken.jpg");
        fs::write(&broken, b"not a JPEG").unwrap();

        assert_eq!(
            date_taken(&with).map(|t| t.iso()).as_deref(),
            Some("2026-10-07 20:03:04.832")
        );
        assert_eq!(
            date_taken(&without).map(|t| t.iso()).as_deref(),
            Some("2026-10-07 20:03:05")
        );
        assert!(date_taken(&broken).is_none());
        assert!(date_taken(&dir.join("missing.jpg")).is_none());
        fs::remove_dir_all(&dir).unwrap();
    }
}
