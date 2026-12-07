// SPDX-License-Identifier: GPL-3.0-or-later

//! The time a video was recorded and how long it is, from the `mvhd` box
//! of an MP4 or MOV file (ISO/IEC 14496-12, 8.2.2; the movie header atom
//! of QuickTime).
//!
//! Only the headers of the boxes are read on the way to `moov`, so a long
//! video costs a few small reads, wherever the camera put `moov`.

use std::io::{self, Read, Seek, SeekFrom};

/// Seconds from 1904-01-01, the start of MP4 time, to 1970-01-01.
const SECONDS_1904_TO_1970: u64 = 2_082_844_800;

/// A malformed file must not keep the scan busy.
const MAX_BOXES: usize = 10_000;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct MovieHeader {
    /// Seconds since 1970 (UTC); `None` when the camera wrote no time.
    pub(crate) created: Option<i64>,
    /// In seconds.
    pub(crate) duration: Option<f64>,
}

/// The `mvhd` box of the movie in `file`, `None` when there is none.
pub(crate) fn movie_header(file: &mut (impl Read + Seek)) -> io::Result<Option<MovieHeader>> {
    let end = file.seek(SeekFrom::End(0))?;
    let Some((moov, moov_end)) = find_box(file, 0, end, b"moov")? else {
        return Ok(None);
    };
    let Some((mvhd, mvhd_end)) = find_box(file, moov, moov_end, b"mvhd")? else {
        return Ok(None);
    };
    file.seek(SeekFrom::Start(mvhd))?;
    let version = read_be(file, 4)? >> 24;
    // Version 1 has 64-bit times and duration.
    let wide = if version == 1 { 8 } else { 4 };
    let created = read_be(file, wide)?;
    if file.stream_position()? > mvhd_end {
        return Ok(None);
    }
    // The rest may be cut off; the time is enough.
    let duration = (|| {
        let _modified = read_be(file, wide)?;
        let timescale = read_be(file, 4)?;
        let duration = read_be(file, wide)?;
        io::Result::Ok((timescale, duration))
    })()
    .ok()
    .filter(|_| file.stream_position().is_ok_and(|p| p <= mvhd_end))
    .filter(|&(timescale, duration)| timescale > 0 && duration > 0 && duration != u64::MAX)
    .map(|(timescale, duration)| duration as f64 / timescale as f64);
    Ok(Some(MovieHeader {
        // Zero stands for no time; nothing was filmed before 1970 either.
        created: created
            .checked_sub(SECONDS_1904_TO_1970)
            .filter(|&s| s > 0)
            .and_then(|s| i64::try_from(s).ok()),
        duration,
    }))
}

/// A big-endian number of `len` bytes, at most 8.
fn read_be(file: &mut impl Read, len: usize) -> io::Result<u64> {
    let mut b = [0; 8];
    file.read_exact(&mut b[8 - len..])?;
    Ok(u64::from_be_bytes(b))
}

/// The first box of type `kind` between `start` and `end`: where its
/// contents start, and where it ends.
fn find_box(
    file: &mut (impl Read + Seek),
    start: u64,
    end: u64,
    kind: &[u8; 4],
) -> io::Result<Option<(u64, u64)>> {
    let mut pos = start;
    for _ in 0..MAX_BOXES {
        if pos.saturating_add(8) > end {
            return Ok(None);
        }
        file.seek(SeekFrom::Start(pos))?;
        let mut header = [0; 8];
        file.read_exact(&mut header)?;
        let size = u32::from_be_bytes([header[0], header[1], header[2], header[3]]);
        let (header_len, size) = match size {
            // The size follows the type, in 64 bits.
            1 => {
                let mut b = [0; 8];
                file.read_exact(&mut b)?;
                (16, u64::from_be_bytes(b))
            }
            // The box goes on to the end.
            0 => (8, end - pos),
            n => (8, u64::from(n)),
        };
        if size < header_len {
            return Ok(None);
        }
        // A box cut short at the end of a file counts up to the end.
        let box_end = pos.saturating_add(size).min(end);
        if &header[4..8] == kind {
            return Ok(Some((pos + header_len, box_end)));
        }
        pos = box_end;
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    fn boxed(kind: &[u8; 4], contents: &[u8]) -> Vec<u8> {
        let mut b = ((contents.len() + 8) as u32).to_be_bytes().to_vec();
        b.extend_from_slice(kind);
        b.extend_from_slice(contents);
        b
    }

    /// `mvhd` version 0 (32-bit times) or 1 (64-bit times), 1.92 s long.
    fn mvhd(version: u8, created: u64) -> Vec<u8> {
        let mut b = vec![version, 0, 0, 0];
        if version == 1 {
            b.extend_from_slice(&created.to_be_bytes());
            b.extend_from_slice(&created.to_be_bytes());
            b.extend_from_slice(&1000u32.to_be_bytes());
            b.extend_from_slice(&1920u64.to_be_bytes());
        } else {
            b.extend_from_slice(&(created as u32).to_be_bytes());
            b.extend_from_slice(&(created as u32).to_be_bytes());
            b.extend_from_slice(&1000u32.to_be_bytes());
            b.extend_from_slice(&1920u32.to_be_bytes());
        }
        b.extend_from_slice(&[0; 80]);
        boxed(b"mvhd", &b)
    }

    fn time_of(file: Vec<u8>) -> Option<i64> {
        header_of(file).and_then(|h| h.created)
    }

    fn header_of(file: Vec<u8>) -> Option<MovieHeader> {
        movie_header(&mut Cursor::new(file)).unwrap()
    }

    /// 2026-10-09 09:37:13 UTC, as the Lumix S5II wrote it.
    const LUMIX: u64 = 1_791_538_633 + SECONDS_1904_TO_1970;

    #[test]
    fn the_time_is_read_wherever_moov_is() {
        let ftyp = boxed(b"ftyp", b"mp42\0\0\0\0mp42isom");
        let mdat = boxed(b"mdat", &[0xAB; 1000]);
        let moov = boxed(b"moov", &[boxed(b"udta", b"x"), mvhd(0, LUMIX)].concat());
        // Moov at the end, as a camera writes it.
        assert_eq!(
            time_of([ftyp.clone(), mdat.clone(), moov.clone()].concat()),
            Some(1_791_538_633)
        );
        // Moov at the start, as after "fast start".
        assert_eq!(time_of([ftyp, moov, mdat].concat()), Some(1_791_538_633));
    }

    #[test]
    fn version_1_has_64_bit_times() {
        let moov = boxed(b"moov", &mvhd(1, LUMIX));
        assert_eq!(
            header_of(moov),
            Some(MovieHeader {
                created: Some(1_791_538_633),
                duration: Some(1.92)
            })
        );
    }

    #[test]
    fn the_duration_is_in_seconds() {
        let moov = boxed(b"moov", &mvhd(0, LUMIX));
        assert_eq!(header_of(moov).unwrap().duration, Some(1.92));
    }

    #[test]
    fn a_64_bit_box_size_is_followed() {
        let mut mdat = 1u32.to_be_bytes().to_vec();
        mdat.extend_from_slice(b"mdat");
        mdat.extend_from_slice(&(16u64 + 100).to_be_bytes());
        mdat.extend_from_slice(&[0; 100]);
        let moov = boxed(b"moov", &mvhd(0, LUMIX));
        assert_eq!(time_of([mdat, moov].concat()), Some(1_791_538_633));
    }

    #[test]
    fn no_time_gives_none() {
        // Zero: the camera did not know the time.
        assert_eq!(time_of(boxed(b"moov", &mvhd(0, 0))), None);
        // No moov, or no mvhd in it.
        assert_eq!(time_of(boxed(b"mdat", &[0; 64])), None);
        assert_eq!(time_of(boxed(b"moov", &boxed(b"trak", &[0; 16]))), None);
        assert_eq!(time_of(Vec::new()), None);
    }

    #[test]
    fn malformed_files_do_not_loop_or_panic() {
        // A size smaller than the header.
        let mut bad = 4u32.to_be_bytes().to_vec();
        bad.extend_from_slice(b"free");
        bad.extend_from_slice(&boxed(b"moov", &mvhd(0, LUMIX)));
        assert_eq!(time_of(bad), None);
        // Cut short: the time is read while it is there.
        let cut = |keep: usize| {
            let mut file = 1000u32.to_be_bytes().to_vec();
            file.extend_from_slice(b"moov");
            file.extend_from_slice(&mvhd(0, LUMIX)[..keep]);
            movie_header(&mut Cursor::new(file))
        };
        assert_eq!(
            cut(20).unwrap(),
            Some(MovieHeader {
                created: Some(1_791_538_633),
                duration: None
            })
        );
        assert!(cut(10).is_err());
    }
}
