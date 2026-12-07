// SPDX-License-Identifier: GPL-3.0-or-later
// From Kadr: src/jpeg/testutil.rs (e79beaa), adapted: without tiff_with_thumbnail, which no test here uses.

//! Builders for synthetic JPEG files used in tests. No real photos are kept
//! in the repository.

use image::codecs::jpeg::JpegEncoder;
use image::{ExtendedColorType, ImageEncoder};

#[derive(Debug, Clone, Copy)]
pub(crate) enum Order {
    Little,
    Big,
}

impl Order {
    fn u16(self, v: u16) -> [u8; 2] {
        match self {
            Self::Little => v.to_le_bytes(),
            Self::Big => v.to_be_bytes(),
        }
    }

    fn u32(self, v: u32) -> [u8; 4] {
        match self {
            Self::Little => v.to_le_bytes(),
            Self::Big => v.to_be_bytes(),
        }
    }
}

pub(crate) struct IfdEntry {
    tag: u16,
    field_type: u16,
    count: u32,
    /// Value bytes, already in the target byte order for SHORT/LONG.
    value: Value,
}

enum Value {
    Short(u16),
    Long(u32),
    Bytes(Vec<u8>),
}

impl IfdEntry {
    pub(crate) fn short(tag: u16, value: u16) -> Self {
        Self {
            tag,
            field_type: 3,
            count: 1,
            value: Value::Short(value),
        }
    }

    pub(crate) fn long(tag: u16, value: u32) -> Self {
        Self {
            tag,
            field_type: 4,
            count: 1,
            value: Value::Long(value),
        }
    }

    pub(crate) fn undefined(tag: u16, bytes: Vec<u8>) -> Self {
        Self {
            tag,
            field_type: 7,
            count: bytes.len() as u32,
            value: Value::Bytes(bytes),
        }
    }
}

/// TIFF data with a single IFD0 holding `entries`; values longer than four
/// bytes go to a data area after the directory.
pub(crate) fn tiff(order: Order, entries: &[IfdEntry]) -> Vec<u8> {
    let mut out = match order {
        Order::Little => b"II*\0".to_vec(),
        Order::Big => b"MM\0*".to_vec(),
    };
    out.extend_from_slice(&order.u32(8));
    out.extend_from_slice(&order.u16(entries.len() as u16));
    let dir_end = 8 + 2 + entries.len() * 12 + 4;
    let mut data_area = Vec::new();
    for e in entries {
        out.extend_from_slice(&order.u16(e.tag));
        out.extend_from_slice(&order.u16(e.field_type));
        out.extend_from_slice(&order.u32(e.count));
        match &e.value {
            Value::Short(v) => {
                out.extend_from_slice(&order.u16(*v));
                out.extend_from_slice(&[0, 0]);
            }
            Value::Long(v) => out.extend_from_slice(&order.u32(*v)),
            Value::Bytes(b) if b.len() <= 4 => {
                let mut field = [0u8; 4];
                field[..b.len()].copy_from_slice(b);
                out.extend_from_slice(&field);
            }
            Value::Bytes(b) => {
                let offset = (dir_end + data_area.len()) as u32;
                out.extend_from_slice(&order.u32(offset));
                data_area.extend_from_slice(b);
            }
        }
    }
    out.extend_from_slice(&[0, 0, 0, 0]); // no next IFD
    out.extend_from_slice(&data_area);
    out
}

pub(crate) fn tiff_with_orientation(order: Order, value: u16) -> Vec<u8> {
    tiff(order, &[IfdEntry::short(0x0112, value)])
}

pub(crate) fn exif_payload(tiff: &[u8]) -> Vec<u8> {
    let mut p = b"Exif\0\0".to_vec();
    p.extend_from_slice(tiff);
    p
}

/// A baseline JPEG with a simple gradient.
pub(crate) fn encode_jpeg(width: u32, height: u32) -> Vec<u8> {
    let mut pixels = Vec::with_capacity((width * height * 3) as usize);
    for y in 0..height {
        for x in 0..width {
            pixels.extend_from_slice(&[(x * 255 / width) as u8, (y * 255 / height) as u8, 128]);
        }
    }
    let mut out = Vec::new();
    JpegEncoder::new_with_quality(&mut out, 80)
        .write_image(&pixels, width, height, ExtendedColorType::Rgb8)
        .unwrap();
    out
}

/// Inserts segments right after SOI.
pub(crate) fn insert_segments(jpeg: &[u8], segments: &[(u8, Vec<u8>)]) -> Vec<u8> {
    let mut out = jpeg[..2].to_vec();
    for (marker, payload) in segments {
        out.extend_from_slice(&[0xFF, *marker]);
        out.extend_from_slice(&((payload.len() + 2) as u16).to_be_bytes());
        out.extend_from_slice(payload);
    }
    out.extend_from_slice(&jpeg[2..]);
    out
}

/// `main` with an APP2 MPF index and `preview` appended after it, laid out
/// like a camera file.
pub(crate) fn with_mpf_preview(main: &[u8], preview: &[u8], order: Order) -> Vec<u8> {
    let build = |main_size: u32, preview_offset: u32| {
        let mut entries = Vec::new();
        for (attr, size, offset) in [
            (0x2003_0000u32, main_size, 0u32),
            (0x0001_0002, preview.len() as u32, preview_offset),
        ] {
            entries.extend_from_slice(&order.u32(attr));
            entries.extend_from_slice(&order.u32(size));
            entries.extend_from_slice(&order.u32(offset));
            entries.extend_from_slice(&[0, 0, 0, 0]);
        }
        let mut payload = b"MPF\0".to_vec();
        payload.extend_from_slice(&tiff(
            order,
            &[
                IfdEntry::undefined(0xB000, b"0100".to_vec()),
                IfdEntry::long(0xB001, 2),
                IfdEntry::undefined(0xB002, entries),
            ],
        ));
        insert_segments(main, &[(0xE2, payload)])
    };
    // The segment size does not depend on the values, so lay it out once to
    // learn the offsets, then build it again with the right ones.
    let draft = build(0, 0);
    let main_len = draft.len() as u32;
    let tiff_base = 2 + 4 + 4; // SOI, marker + length, "MPF\0"
    let mut out = build(main_len, main_len - tiff_base);
    out.extend_from_slice(preview);
    out
}
