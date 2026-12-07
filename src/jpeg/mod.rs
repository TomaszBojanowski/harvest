// SPDX-License-Identifier: GPL-3.0-or-later
// From Kadr: src/jpeg/mod.rs (e79beaa), adapted: without the digest of the picture, which only a metadata writer needs.

//! A small, defensive reader for the structure of JPEG files.
//!
//! It reads only the header segments (everything before the first scan) and
//! never trusts a length or an offset from the file: malformed input gives an
//! error or `None`, never a panic.

mod exif;
mod ifd;
mod mpf;
#[cfg(test)]
pub(crate) mod testutil;

pub(crate) use exif::orientation;
pub(crate) use mpf::find_preview;

use std::fmt;
use std::io::{self, Read, Seek, SeekFrom};

/// Header segments are at most 64 kB each, so this bounds the work for a
/// broken file that keeps repeating markers.
const MAX_SEGMENTS: usize = 1024;

#[derive(Debug)]
pub(crate) enum JpegError {
    NotJpeg,
    Malformed(&'static str),
    Io(io::Error),
}

impl fmt::Display for JpegError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotJpeg => write!(f, "not a JPEG file"),
            Self::Malformed(what) => write!(f, "malformed JPEG: {what}"),
            Self::Io(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for JpegError {}

impl From<io::Error> for JpegError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

/// Size of the image as stored in the frame header (before EXIF rotation).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FrameSize {
    pub(crate) width: u32,
    pub(crate) height: u32,
}

/// The APP2 "MPF" segment (CIPA DC-007).
#[derive(Debug)]
pub(crate) struct MpfSegment {
    /// TIFF-structured data that follows the `MPF\0` identifier.
    pub(crate) tiff: Vec<u8>,
    /// Absolute file offset of that TIFF header. Image offsets in the MP index
    /// are relative to it.
    pub(crate) base: u64,
}

#[derive(Debug, Default)]
pub(crate) struct JpegInfo {
    /// TIFF data of the APP1 "Exif" segment.
    pub(crate) exif: Option<Vec<u8>>,
    pub(crate) mpf: Option<MpfSegment>,
    pub(crate) frame: Option<FrameSize>,
}

/// Reads the header segments of a JPEG file, stopping at the first scan.
pub(crate) fn read_info<R: Read + Seek>(r: &mut R) -> Result<JpegInfo, JpegError> {
    let mut soi = [0u8; 2];
    r.read_exact(&mut soi).map_err(|_| JpegError::NotJpeg)?;
    if soi != [0xFF, 0xD8] {
        return Err(JpegError::NotJpeg);
    }

    let mut info = JpegInfo::default();
    for _ in 0..MAX_SEGMENTS {
        let marker = read_marker(r)?;
        match marker {
            // End of image, or start of scan: no more header segments.
            0xD9 | 0xDA => break,
            // Markers without a length.
            0x01 | 0xD0..=0xD7 => continue,
            0xD8 => return Err(JpegError::Malformed("second SOI marker")),
            _ => {}
        }

        let length = read_u16_be(r)?;
        if length < 2 {
            return Err(JpegError::Malformed("segment length below 2"));
        }
        let payload_len = usize::from(length - 2);
        let start = r.stream_position()?;

        match marker {
            0xE1 if info.exif.is_none() => {
                let payload = read_vec(r, payload_len)?;
                if let Some(tiff) = payload.strip_prefix(b"Exif\0\0") {
                    info.exif = Some(tiff.to_vec());
                }
            }
            0xE2 if info.mpf.is_none() => {
                let payload = read_vec(r, payload_len)?;
                if let Some(tiff) = payload.strip_prefix(b"MPF\0") {
                    info.mpf = Some(MpfSegment {
                        tiff: tiff.to_vec(),
                        base: start + 4,
                    });
                }
            }
            // Start of frame, except DHT (C4), JPG (C8) and DAC (CC).
            0xC0..=0xCF if !matches!(marker, 0xC4 | 0xC8 | 0xCC) => {
                let payload = read_vec(r, payload_len)?;
                if payload.len() < 5 {
                    return Err(JpegError::Malformed("frame header too short"));
                }
                if info.frame.is_none() {
                    info.frame = Some(FrameSize {
                        height: u32::from(u16::from_be_bytes([payload[1], payload[2]])),
                        width: u32::from(u16::from_be_bytes([payload[3], payload[4]])),
                    });
                }
            }
            _ => {}
        }

        r.seek(SeekFrom::Start(start + payload_len as u64))?;
    }
    Ok(info)
}

fn read_marker<R: Read>(r: &mut R) -> Result<u8, JpegError> {
    let mut byte = [0u8; 1];
    r.read_exact(&mut byte)?;
    if byte[0] != 0xFF {
        return Err(JpegError::Malformed("expected a marker"));
    }
    // Any number of 0xFF fill bytes may precede the marker code.
    loop {
        r.read_exact(&mut byte)?;
        if byte[0] != 0xFF {
            return Ok(byte[0]);
        }
    }
}

fn read_u16_be<R: Read>(r: &mut R) -> io::Result<u16> {
    let mut b = [0u8; 2];
    r.read_exact(&mut b)?;
    Ok(u16::from_be_bytes(b))
}

fn read_vec<R: Read>(r: &mut R, len: usize) -> io::Result<Vec<u8>> {
    let mut v = vec![0u8; len];
    r.read_exact(&mut v)?;
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::testutil::*;
    use super::*;
    use std::io::Cursor;

    #[test]
    fn reads_frame_size() {
        let jpeg = encode_jpeg(64, 48);
        let info = read_info(&mut Cursor::new(&jpeg)).unwrap();
        assert_eq!(
            info.frame,
            Some(FrameSize {
                width: 64,
                height: 48
            })
        );
        assert!(info.exif.is_none());
        assert!(info.mpf.is_none());
    }

    #[test]
    fn rejects_non_jpeg() {
        for data in [&b""[..], b"\x89PNG\r\n", b"\xFF"] {
            assert!(matches!(
                read_info(&mut Cursor::new(data)),
                Err(JpegError::NotJpeg)
            ));
        }
    }

    #[test]
    fn finds_exif_segment() {
        let tiff = tiff_with_orientation(Order::Little, 6);
        let jpeg = insert_segments(&encode_jpeg(16, 16), &[(0xE1, exif_payload(&tiff))]);
        let info = read_info(&mut Cursor::new(&jpeg)).unwrap();
        assert_eq!(info.exif.as_deref(), Some(&tiff[..]));
    }

    #[test]
    fn skips_fill_bytes_before_markers() {
        let jpeg = encode_jpeg(16, 16);
        let mut padded = jpeg[..2].to_vec();
        padded.extend_from_slice(&[0xFF, 0xFF]);
        padded.extend_from_slice(&jpeg[2..]);
        let info = read_info(&mut Cursor::new(&padded)).unwrap();
        assert!(info.frame.is_some());
    }

    #[test]
    fn truncated_files_never_panic() {
        let tiff = tiff_with_orientation(Order::Big, 3);
        let main = insert_segments(&encode_jpeg(64, 48), &[(0xE1, exif_payload(&tiff))]);
        let jpeg = with_mpf_preview(&main, &encode_jpeg(32, 24), Order::Little);
        for len in 0..jpeg.len() {
            let _ = read_info(&mut Cursor::new(&jpeg[..len]));
        }
    }

    #[test]
    fn rejects_short_segment_length() {
        let mut jpeg = vec![0xFF, 0xD8, 0xFF, 0xE1, 0x00, 0x01];
        jpeg.extend_from_slice(&[0; 8]);
        assert!(matches!(
            read_info(&mut Cursor::new(&jpeg)),
            Err(JpegError::Malformed(_))
        ));
    }
}
