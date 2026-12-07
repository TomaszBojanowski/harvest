// SPDX-License-Identifier: GPL-3.0-or-later

//! The metadata segments of a JPEG, read without the rest of the file.
//!
//! A card answers slowly, so Harvest reads the few kilobytes Exiv2 needs
//! and hands them over as a JPEG of their own: SOI, the APPn segments, EOI.
//! On a Lumix S5II card (590 JPEG, 53 RW2, cache dropped) Exiv2 opening the
//! files took 5.2 s and 7.1 s; reading just the segments without read-ahead
//! takes 1.6 s and 0.2 s. A Panasonic RW2 keeps its EXIF in an embedded
//! JPEG (`JpgFromRaw`), as Exiv2 reads it too.

use std::fs::File;
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::FileExt;
use std::path::Path;

/// Enough for the usual APP0 and a full APP1 at once.
const HEAD: usize = 72 * 1024;

/// A malformed file must not keep the scan busy.
const MAX_SEGMENTS: usize = 64;

/// Opens `path` for reading only, asking the kernel not to read ahead: the
/// read-ahead of a whole window per file is most of the time on a card.
#[allow(unsafe_code, reason = "posix_fadvise has no safe wrapper in std")]
pub(crate) fn open(path: &Path) -> io::Result<File> {
    let file = crate::source_file::open(path)?;
    // SAFETY: a valid descriptor; the advice changes no data.
    unsafe {
        libc::posix_fadvise(file.as_raw_fd(), 0, 0, libc::POSIX_FADV_RANDOM);
    }
    Ok(file)
}

/// Drops the file at `path` from the page cache: looking through the photos
/// on disk reads the headers of many files once, and what is in use stays.
#[allow(unsafe_code, reason = "posix_fadvise has no safe wrapper in std")]
pub(crate) fn forget(path: &Path) {
    if let Ok(file) = crate::source_file::open(path) {
        // SAFETY: a valid descriptor; the advice changes no data.
        unsafe {
            libc::posix_fadvise(file.as_raw_fd(), 0, 0, libc::POSIX_FADV_DONTNEED);
        }
    }
}

/// The metadata segments of the JPEG in `file` between `start` and `end`,
/// as a JPEG of their own. `None` when there is no JPEG there, or no EXIF
/// was found in it: Exiv2 then reads the whole file, in case its segments
/// are laid out in a way this misses.
pub(crate) fn jpeg_segments(file: &File, start: u64, end: u64) -> io::Result<Option<Vec<u8>>> {
    let head = read_at(file, start, HEAD.min(end.saturating_sub(start) as usize))?;
    if !head.starts_with(&[0xFF, 0xD8]) {
        return Ok(None);
    }
    let bytes = |pos: u64, len: usize| -> io::Result<Vec<u8>> {
        let (from, to) = (pos as usize, pos as usize + len);
        if to <= head.len() {
            Ok(head[from..to].to_vec())
        } else {
            read_at(file, start + pos, len)
        }
    };

    let mut out = vec![0xFF, 0xD8];
    let mut has_exif = false;
    let mut pos: u64 = 2;
    for _ in 0..MAX_SEGMENTS {
        if start + pos + 4 > end {
            break;
        }
        let header = bytes(pos, 4)?;
        if header.len() < 4 || header[0] != 0xFF {
            break;
        }
        let marker = header[1];
        // Image data starts, or the image ends: no metadata after this.
        if marker == 0xDA || marker == 0xD9 {
            break;
        }
        let len = u64::from(u16::from_be_bytes([header[2], header[3]]));
        if len < 2 {
            break;
        }
        if (0xE0..=0xEF).contains(&marker) {
            let segment = bytes(pos, 2 + len as usize)?;
            if segment.len() as u64 != 2 + len {
                break;
            }
            has_exif |= marker == 0xE1 && segment[4..].starts_with(b"Exif\0\0");
            out.extend_from_slice(&segment);
        }
        pos += 2 + len;
    }
    out.extend_from_slice(&[0xFF, 0xD9]);
    Ok(has_exif.then_some(out))
}

/// Where the JPEG inside a Panasonic RW2 is: tag 0x002E (`JpgFromRaw`) of
/// its first IFD, a little-endian TIFF with the magic number 0x55.
pub(crate) fn rw2_jpeg(file: &File) -> io::Result<Option<(u64, u64)>> {
    let header = read_at(file, 0, 8)?;
    if !header.starts_with(b"IIU\0") || header.len() < 8 {
        return Ok(None);
    }
    let ifd = u64::from(u32::from_le_bytes([
        header[4], header[5], header[6], header[7],
    ]));
    let count = read_at(file, ifd, 2)?;
    if count.len() < 2 {
        return Ok(None);
    }
    let count = usize::from(u16::from_le_bytes([count[0], count[1]]));
    let entries = read_at(file, ifd + 2, count * 12)?;
    Ok(entries.as_chunks::<12>().0.iter().find_map(|entry| {
        let tag = u16::from_le_bytes([entry[0], entry[1]]);
        let size = u32::from_le_bytes([entry[4], entry[5], entry[6], entry[7]]);
        let offset = u32::from_le_bytes([entry[8], entry[9], entry[10], entry[11]]);
        (tag == 0x002E).then(|| (u64::from(offset), u64::from(offset) + u64::from(size)))
    }))
}

/// Up to `len` bytes at `pos`; fewer at the end of the file.
fn read_at(file: &File, pos: u64, len: usize) -> io::Result<Vec<u8>> {
    let mut buf = vec![0; len];
    let mut filled = 0;
    while filled < len {
        match file.read_at(&mut buf[filled..], pos + filled as u64) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    buf.truncate(filled);
    Ok(buf)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    fn segment(marker: u8, data: &[u8]) -> Vec<u8> {
        let mut s = vec![0xFF, marker];
        s.extend_from_slice(&((data.len() + 2) as u16).to_be_bytes());
        s.extend_from_slice(data);
        s
    }

    fn temp_file(name: &str, contents: &[u8]) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!("harvest-{name}-{}", std::process::id()));
        fs::write(&path, contents).unwrap();
        path
    }

    #[test]
    fn only_the_metadata_segments_are_kept() {
        let app0 = segment(0xE0, b"JFIF\0\x01\x02");
        let exif = segment(0xE1, &[b"Exif\0\0".as_slice(), &[7; 60_000]].concat());
        // Reaches past the head: read on its own.
        let xmp = segment(
            0xE1,
            &[b"http://ns.adobe.com/xap/1.0/\0".as_slice(), &[8; 30_000]].concat(),
        );
        let dqt = segment(0xDB, &[1; 64]);
        let jpeg = [
            &[0xFF, 0xD8][..],
            &app0,
            &exif,
            &xmp,
            &dqt,
            &segment(0xDA, &[0; 10]),
            &[0x55; 5000],
            &[0xFF, 0xD9],
        ]
        .concat();
        let path = temp_file("segments.jpg", &jpeg);
        let file = open(&path).unwrap();
        let out = jpeg_segments(&file, 0, jpeg.len() as u64).unwrap().unwrap();
        assert_eq!(
            out,
            [&[0xFF, 0xD8][..], &app0, &exif, &xmp, &[0xFF, 0xD9]].concat()
        );
        fs::remove_file(&path).unwrap();
    }

    #[test]
    fn no_exif_gives_none() {
        let path = temp_file("not.jpg", b"GIF89a");
        let file = open(&path).unwrap();
        assert_eq!(jpeg_segments(&file, 0, 6).unwrap(), None);
        fs::remove_file(&path).unwrap();

        let app1 = segment(0xE1, &[0; 100]);
        let cut = [&[0xFF, 0xD8][..], &app1[..50]].concat();
        let path = temp_file("cut.jpg", &cut);
        let file = open(&path).unwrap();
        assert_eq!(jpeg_segments(&file, 0, cut.len() as u64).unwrap(), None);
        fs::remove_file(&path).unwrap();
    }

    #[test]
    fn the_jpeg_inside_an_rw2_is_found() {
        let embedded = [
            &[0xFF, 0xD8][..],
            &segment(0xE1, b"Exif\0\0xx"),
            &[0xFF, 0xD9],
        ]
        .concat();
        // Header, then IFD0 at 8 with two entries, then the JPEG at 38.
        let mut rw2 = b"IIU\0\x08\0\0\0".to_vec();
        rw2.extend_from_slice(&2u16.to_le_bytes());
        for (tag, size, offset) in [(0x0001u16, 4u32, 0u32), (0x002E, embedded.len() as u32, 38)] {
            rw2.extend_from_slice(&tag.to_le_bytes());
            rw2.extend_from_slice(&7u16.to_le_bytes());
            rw2.extend_from_slice(&size.to_le_bytes());
            rw2.extend_from_slice(&offset.to_le_bytes());
        }
        rw2.extend_from_slice(&0u32.to_le_bytes());
        assert_eq!(rw2.len(), 38);
        rw2.extend_from_slice(&embedded);

        let path = temp_file("p.rw2", &rw2);
        let file = open(&path).unwrap();
        let (start, end) = rw2_jpeg(&file).unwrap().unwrap();
        assert_eq!((start, end), (38, 38 + embedded.len() as u64));
        assert_eq!(jpeg_segments(&file, start, end).unwrap().unwrap(), embedded);
        fs::remove_file(&path).unwrap();
    }
}
