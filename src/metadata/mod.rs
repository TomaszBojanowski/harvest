// SPDX-License-Identifier: GPL-3.0-or-later

//! The metadata of photos, read through gexiv2 0.16 with the binding of
//! Kadr (PLAN.md 3), cut down to reading: Harvest never writes into a file
//! from the card (PLAN.md 1.1).

mod ffi;
mod gexiv2;
pub(crate) mod head;

use std::io::Read;
use std::ops::Deref;
use std::path::Path;

pub(crate) use gexiv2::{Error, Metadata, init};

use crate::dates::LocalTime;

/// What a photo says of itself.
#[derive(Clone, Debug, Default)]
pub(crate) struct PhotoDetails {
    /// When it was taken, from EXIF `DateTimeOriginal` and
    /// `SubSecTimeOriginal`.
    pub(crate) time: Option<LocalTime>,
    /// The model of the camera, from EXIF `Model`.
    pub(crate) camera: Option<String>,
}

/// The details of the photo at `path`; none when it has no EXIF or cannot
/// be read.
pub(crate) fn photo_details(path: &Path) -> PhotoDetails {
    let Some(metadata) = open(path) else {
        return PhotoDetails::default();
    };
    let tag = |name: &str| metadata.tag_string(name).ok().flatten();
    let subsec = tag("Exif.Photo.SubSecTimeOriginal");
    PhotoDetails {
        time: tag("Exif.Photo.DateTimeOriginal")
            .and_then(|datetime| LocalTime::from_exif(&datetime, subsec.as_deref())),
        camera: tag("Exif.Image.Model")
            .map(|model| model.trim_matches([' ', '\0']).to_owned())
            .filter(|model| !model.is_empty()),
    }
}

/// The fields of the EXIF of the photo at `path` by their `keys`, for
/// people: `LensModel` of `Exif.Photo`, `Exif.Image` or `Exif.GPSInfo`, or
/// a whole key such as `Exif.Photo.FNumber`. One that is not there, or is
/// empty, is left out.
pub(crate) fn exif_values(
    path: &Path,
    keys: &[&str],
) -> std::collections::BTreeMap<String, String> {
    let Some(metadata) = open(path) else {
        return std::collections::BTreeMap::new();
    };
    let value = |key: &str| {
        let whole = key.contains('.').then(|| key.to_owned());
        let groups = ["Exif.Photo", "Exif.Image", "Exif.GPSInfo"];
        let tags = match whole {
            Some(tag) => vec![tag],
            None => groups.map(|group| format!("{group}.{key}")).to_vec(),
        };
        (tags.iter())
            .find_map(|tag| metadata.tag_for_people(tag).ok().flatten())
            .map(|value| value.trim_matches([' ', '\0']).to_owned())
            .filter(|value| !value.is_empty())
    };
    (keys.iter())
        .filter_map(|key| Some(((*key).to_owned(), value(key)?)))
        .collect()
}

/// How much of another file is read first: its metadata is usually there.
const FIRST_READ: u64 = 4 * 1024 * 1024;

/// A larger file is not read into memory for its metadata.
const LARGEST_READ: u64 = 1024 * 1024 * 1024;

/// Metadata read from a file in memory. Exiv2 reads previews from the same
/// bytes later, so they stay as long as it does.
pub(crate) struct InMemory {
    // Dropped before the bytes it points to.
    metadata: Metadata,
    _bytes: Vec<u8>,
}

impl Deref for InMemory {
    type Target = Metadata;

    fn deref(&self) -> &Metadata {
        &self.metadata
    }
}

/// The first `limit` bytes of the file at `path`, read by us: a library
/// opening the path would update its time of access.
fn read_source(path: &Path, limit: u64) -> Result<Vec<u8>, Error> {
    let error = |e: std::io::Error| Error(format!("{}: {e}", path.display()));
    let mut bytes = Vec::new();
    crate::source_file::open(path)
        .map_err(error)?
        .take(limit)
        .read_to_end(&mut bytes)
        .map_err(error)?;
    Ok(bytes)
}

/// The metadata of the whole file at `path`, with its previews.
pub(crate) fn open_whole(path: &Path) -> Result<InMemory, Error> {
    let bytes = read_source(path, LARGEST_READ)?;
    Ok(InMemory {
        metadata: Metadata::open_buf(&bytes)?,
        _bytes: bytes,
    })
}

/// The metadata of a file that is neither a JPEG nor an RW2: from its
/// start, and from all of it when the date is not there.
fn open_other(path: &Path) -> Option<InMemory> {
    let bytes = read_source(path, FIRST_READ).ok()?;
    let whole = (bytes.len() as u64) < FIRST_READ;
    match Metadata::open_buf(&bytes) {
        Ok(metadata)
            if whole
                || matches!(
                    metadata.tag_string("Exif.Photo.DateTimeOriginal"),
                    Ok(Some(_))
                ) =>
        {
            Some(InMemory {
                metadata,
                _bytes: bytes,
            })
        }
        _ if whole => None,
        _ => open_whole(path).ok(),
    }
}

/// The metadata of the file at `path`. From a JPEG or an RW2 only its
/// metadata segments are read (see `head`); from anything else, or a file
/// those segments cannot be found in, as much as Exiv2 needs.
fn open(path: &Path) -> Option<InMemory> {
    let segments = (|| {
        let file = head::open(path)?;
        let len = file.metadata()?.len();
        match head::rw2_jpeg(&file)? {
            Some((start, end)) => head::jpeg_segments(&file, start, end.min(len)),
            None => head::jpeg_segments(&file, 0, len),
        }
    })();
    match segments {
        Ok(Some(segments)) => Some(InMemory {
            metadata: Metadata::open_buf(&segments).ok()?,
            _bytes: segments,
        }),
        _ => open_other(path),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::fs;

    use super::*;

    /// A JPEG with nothing but EXIF `DateTimeOriginal` (and
    /// `SubSecTimeOriginal` when given): a little-endian TIFF with IFD0
    /// pointing to the Exif IFD.
    pub(crate) fn exif_jpeg(datetime: &str, subsec: Option<&str>) -> Vec<u8> {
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
            photo_details(&with).time.map(|t| t.iso()).as_deref(),
            Some("2026-10-07 20:03:04.832")
        );
        assert_eq!(
            photo_details(&without).time.map(|t| t.iso()).as_deref(),
            Some("2026-10-07 20:03:05")
        );
        assert!(photo_details(&broken).time.is_none());
        assert!(photo_details(&dir.join("missing.jpg")).time.is_none());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_camera_comes_from_exif() {
        if let Err(e) = init() {
            crate::test_env::skip("the_camera_comes_from_exif", &e.to_string());
            return;
        }
        let card = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/karta/DCIM/100TEST");
        let camera = |name: &str| photo_details(&card.join(name)).camera;
        assert_eq!(camera("P1000001.JPG").as_deref(), Some("DC-S5M2"));
        assert_eq!(camera("P1000002.RW2").as_deref(), Some("DC-S5M2"));
        // A photo without EXIF.
        assert_eq!(camera("P1000004.JPG"), None);
    }

    /// Any field by its key, as people read it; one that is not there is
    /// left out.
    #[test]
    fn a_field_of_exif_comes_by_its_key() {
        if let Err(e) = init() {
            crate::test_env::skip("a_field_of_exif_comes_by_its_key", &e.to_string());
            return;
        }
        let card = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/karta/DCIM/100TEST");
        let values = exif_values(
            &card.join("P1000001.JPG"),
            &[
                "Model",
                "Exif.Image.Model",
                "DateTimeOriginal",
                "ExifVersion",
                "LensModel",
                "",
                "Exif.No.Such",
                "a b",
            ],
        );
        let get = |key: &str| values.get(key).map(String::as_str);
        assert_eq!(get("Model"), Some("DC-S5M2"));
        assert_eq!(get("Exif.Image.Model"), Some("DC-S5M2"));
        // Not the bytes of it.
        assert_eq!(get("ExifVersion"), Some("2.32"));
        assert_eq!(values.len(), 4, "{values:?}");
        assert!(exif_values(&card.join("P1000004.JPG"), &["Model"]).is_empty());
        assert!(exif_values(&card.join("missing.JPG"), &["Model"]).is_empty());
    }
}
