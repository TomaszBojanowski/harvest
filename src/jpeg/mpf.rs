// SPDX-License-Identifier: GPL-3.0-or-later
// From Kadr: src/jpeg/mpf.rs (e79beaa), adapted: items are pub(crate).

//! Large previews stored by cameras in the Multi-Picture Format (CIPA DC-007).
//!
//! A Panasonic S5II JPEG holds the 6000×4000 photo followed by a 1620×1080
//! JPEG preview, referenced from the APP2 "MPF" segment. Decoding that preview
//! is about 8× faster than decoding the photo itself.
//!
//! The index cannot be trusted: tools that rewrite the photo (e.g. digiKam
//! rotating it losslessly) may drop the preview but keep the MPF segment,
//! which then points past the end of the file. Every candidate is therefore
//! checked against the file before use.

use std::io::{Cursor, Read, Seek, SeekFrom};

use super::ifd::Tiff;
use super::{FrameSize, JpegInfo, MpfSegment, read_info};

const TAG_MP_ENTRY: u16 = 0xB002;
const ENTRY_LEN: usize = 16;
const MAX_ENTRIES: usize = 64;
/// Larger "previews" are not previews.
const MAX_PREVIEW_BYTES: u64 = 32 * 1024 * 1024;
/// MP type codes of "large thumbnail" images (VGA and full-HD class).
const LARGE_THUMBNAIL_TYPES: [u32; 2] = [0x01_0001, 0x01_0002];
/// Allowed difference between the aspect ratios of preview and photo: 2 %.
const ASPECT_TOLERANCE_DIVISOR: u64 = 50;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct MpEntry {
    pub(crate) attribute: u32,
    pub(crate) size: u32,
    /// Absolute offset in the file; 0 for the primary image.
    pub(crate) offset: u64,
}

impl MpEntry {
    fn image_type(&self) -> u32 {
        self.attribute & 0x00FF_FFFF
    }
}

/// A validated preview: complete JPEG data and its frame size.
#[derive(Debug)]
pub(crate) struct Preview {
    pub(crate) data: Vec<u8>,
    pub(crate) size: FrameSize,
}

/// Entries of the MP index, as stored (not validated).
pub(super) fn entries(mpf: &MpfSegment) -> Vec<MpEntry> {
    let Some(tiff) = Tiff::parse(&mpf.tiff) else {
        return Vec::new();
    };
    let Some(data) = tiff
        .first_ifd()
        .and_then(|ifd| ifd.find(TAG_MP_ENTRY))
        .and_then(|e| e.data(&tiff))
    else {
        return Vec::new();
    };
    let order = tiff.order();
    data.as_chunks::<ENTRY_LEN>()
        .0
        .iter()
        .take(MAX_ENTRIES)
        .map(|c| {
            let u32_at = |i: usize| order.u32([c[i], c[i + 1], c[i + 2], c[i + 3]]);
            let offset = u64::from(u32_at(8));
            MpEntry {
                attribute: u32_at(0),
                size: u32_at(4),
                offset: if offset == 0 { 0 } else { mpf.base + offset },
            }
        })
        .collect()
}

/// The largest MPF preview that passes validation, or `None`.
///
/// A preview is accepted only if it lies within the file, starts with a JPEG
/// SOI marker, has a readable frame header, is at least `min_long_edge` pixels
/// on its longer side and has the same aspect ratio as the photo.
pub(crate) fn find_preview<R: Read + Seek>(
    r: &mut R,
    file_len: u64,
    info: &JpegInfo,
    min_long_edge: u32,
) -> Option<Preview> {
    let mpf = info.mpf.as_ref()?;
    let photo = info.frame?;
    entries(mpf)
        .into_iter()
        .filter(|e| e.offset != 0 && LARGE_THUMBNAIL_TYPES.contains(&e.image_type()))
        .filter_map(|e| read_valid(r, file_len, &e, photo, min_long_edge))
        .max_by_key(|p| u64::from(p.size.width) * u64::from(p.size.height))
}

fn read_valid<R: Read + Seek>(
    r: &mut R,
    file_len: u64,
    entry: &MpEntry,
    photo: FrameSize,
    min_long_edge: u32,
) -> Option<Preview> {
    let size = u64::from(entry.size);
    if !(4..=MAX_PREVIEW_BYTES).contains(&size) || entry.offset.checked_add(size)? > file_len {
        return None;
    }
    r.seek(SeekFrom::Start(entry.offset)).ok()?;
    let mut data = vec![0u8; usize::try_from(size).ok()?];
    r.read_exact(&mut data).ok()?;
    if !data.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return None;
    }
    let frame = read_info(&mut Cursor::new(&data)).ok()?.frame?;
    if frame.width.max(frame.height) < min_long_edge || !same_aspect(frame, photo) {
        return None;
    }
    Some(Preview { data, size: frame })
}

fn same_aspect(a: FrameSize, b: FrameSize) -> bool {
    if a.width == 0 || a.height == 0 || b.width == 0 || b.height == 0 {
        return false;
    }
    // |a.w/a.h − b.w/b.h| ≤ 2 % of b.w/b.h, without floating point.
    let lhs = u64::from(a.width) * u64::from(b.height);
    let rhs = u64::from(b.width) * u64::from(a.height);
    lhs.abs_diff(rhs) * ASPECT_TOLERANCE_DIVISOR <= rhs
}

#[cfg(test)]
mod tests {
    use super::super::testutil::*;
    use super::*;

    fn info_of(jpeg: &[u8]) -> JpegInfo {
        read_info(&mut Cursor::new(jpeg)).unwrap()
    }

    fn find(jpeg: &[u8], min_long_edge: u32) -> Option<Preview> {
        find_preview(
            &mut Cursor::new(jpeg),
            jpeg.len() as u64,
            &info_of(jpeg),
            min_long_edge,
        )
    }

    #[test]
    fn finds_valid_preview_in_both_orders() {
        for order in [Order::Little, Order::Big] {
            let preview = encode_jpeg(96, 64);
            let jpeg = with_mpf_preview(&encode_jpeg(300, 200), &preview, order);
            let found = find(&jpeg, 64).expect("preview");
            assert_eq!(found.data, preview);
            assert_eq!(
                found.size,
                FrameSize {
                    width: 96,
                    height: 64
                }
            );
        }
    }

    #[test]
    fn lists_primary_and_preview_entries() {
        let jpeg = with_mpf_preview(&encode_jpeg(300, 200), &encode_jpeg(96, 64), Order::Big);
        let info = info_of(&jpeg);
        let list = entries(info.mpf.as_ref().unwrap());
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].offset, 0);
        assert_eq!(list[1].image_type(), 0x01_0002);
    }

    #[test]
    fn rejects_preview_beyond_end_of_file() {
        // Like a photo rotated by digiKam: the preview was cut off, the MPF
        // segment stayed.
        let full = with_mpf_preview(&encode_jpeg(300, 200), &encode_jpeg(96, 64), Order::Little);
        let main_len = full.len() - encode_jpeg(96, 64).len();
        let cut = &full[..main_len];
        assert!(find(cut, 64).is_none());
    }

    #[test]
    fn rejects_preview_without_soi() {
        let mut bad = encode_jpeg(96, 64);
        bad[1] = 0x00;
        let jpeg = with_mpf_preview(&encode_jpeg(300, 200), &bad, Order::Little);
        assert!(find(&jpeg, 64).is_none());
    }

    #[test]
    fn rejects_preview_with_other_aspect_ratio() {
        // Portrait photo with a landscape preview.
        let jpeg = with_mpf_preview(&encode_jpeg(200, 300), &encode_jpeg(96, 64), Order::Little);
        assert!(find(&jpeg, 64).is_none());
    }

    #[test]
    fn rejects_preview_smaller_than_requested() {
        let jpeg = with_mpf_preview(&encode_jpeg(300, 200), &encode_jpeg(96, 64), Order::Little);
        assert!(find(&jpeg, 97).is_none());
        assert!(find(&jpeg, 96).is_some());
    }

    #[test]
    fn no_mpf_segment_gives_none() {
        assert!(find(&encode_jpeg(300, 200), 1).is_none());
    }

    #[test]
    fn truncated_files_never_panic() {
        let jpeg = with_mpf_preview(&encode_jpeg(120, 80), &encode_jpeg(48, 32), Order::Big);
        for len in 0..jpeg.len() {
            let data = &jpeg[..len];
            if let Ok(info) = read_info(&mut Cursor::new(data)) {
                let _ = find_preview(&mut Cursor::new(data), len as u64, &info, 1);
            }
        }
    }

    #[test]
    fn aspect_comparison() {
        let s = |width, height| FrameSize { width, height };
        assert!(same_aspect(s(1620, 1080), s(6000, 4000)));
        assert!(!same_aspect(s(1620, 1080), s(4000, 6000)));
        assert!(!same_aspect(s(0, 1080), s(6000, 4000)));
        assert!(same_aspect(s(1632, 1080), s(6000, 4000))); // 0.7 % off
        assert!(!same_aspect(s(1680, 1080), s(6000, 4000))); // 3.7 % off
    }
}
