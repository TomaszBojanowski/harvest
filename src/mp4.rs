// SPDX-License-Identifier: GPL-3.0-or-later

//! The time a video was recorded and how long it is, from the `mvhd` box
//! of an MP4 or MOV file (ISO/IEC 14496-12, 8.2.2; the movie header atom
//! of QuickTime), and the model of its camera (D81), from where the makers
//! put it in `moov`. ExifTool tells where that is (QuickTime.pm and
//! Panasonic.pm).
//!
//! Only the headers of the boxes are read on the way to `moov`, so a long
//! video costs a few small reads, wherever the camera put `moov`.

use std::io::{self, Read, Seek, SeekFrom};

/// Seconds from 1904-01-01, the start of MP4 time, to 1970-01-01.
const SECONDS_1904_TO_1970: u64 = 2_082_844_800;

/// A malformed file must not keep the scan busy.
const MAX_BOXES: usize = 10_000;

/// The longest model read.
const MAX_MODEL: u64 = 128;

/// The most read of the keys of a video of Apple.
const MAX_KEYS: u64 = 64 * 1024;

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct MovieHeader {
    /// Seconds since 1970 (UTC); `None` when the camera wrote no time.
    pub(crate) created: Option<i64>,
    /// In seconds.
    pub(crate) duration: Option<f64>,
    /// The model of the camera, as the EXIF of its photos has it.
    pub(crate) camera: Option<String>,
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
        // A video whose model cannot be read is one that names none.
        camera: model(file, moov, moov_end).ok().flatten(),
    }))
}

/// The model of the camera in the `moov` between `start` and `end`.
fn model(file: &mut (impl Read + Seek), start: u64, end: u64) -> io::Result<Option<String>> {
    let found = model_of_maker(file, start, end)?;
    if found.is_some() {
        return Ok(found);
    }
    let found = model_of_apple(file, start, end)?;
    if found.is_some() {
        return Ok(found);
    }
    let Some((udta, udta_end)) = find_box(file, start, end, b"udta")? else {
        return Ok(None);
    };
    // The length of the text and its language come first.
    if let Some((at, to)) = find_box(file, udta, udta_end, b"\xA9mod")? {
        return Ok(text(&read_at(file, at, to)?, 4));
    }
    // A version, flags and a language, as 3GPP has the texts of `udta`.
    match find_box(file, udta, udta_end, b"modl")? {
        Some((at, to)) => Ok(text(&read_at(file, at, to)?, 6)),
        None => Ok(None),
    }
}

/// The model in the data of Panasonic (`PANA`) or of Leica (`LEIC`) in
/// `udta`: megabytes with a preview, the model in the first bytes.
fn model_of_maker(
    file: &mut (impl Read + Seek),
    start: u64,
    end: u64,
) -> io::Result<Option<String>> {
    let Some((udta, udta_end)) = find_box(file, start, end, b"udta")? else {
        return Ok(None);
    };
    let mut found = find_box(file, udta, udta_end, b"PANA")?;
    if found.is_none() {
        found = find_box(file, udta, udta_end, b"LEIC")?;
    }
    let Some((at, to)) = found else {
        return Ok(None);
    };
    let data = read_at(file, at, to)?;
    if data.starts_with(b"LEICA") {
        return Ok(text(&data, 0x16));
    }
    // Where it is depends on the camera: an S5II has it at 12, older ones
    // at 4. What is there in the others is no text.
    Ok([4, 12].into_iter().find_map(|from| {
        let end = data.len().min(from + 16);
        text(&data[..end], from).filter(|model| model.len() >= 6 && model.is_ascii())
    }))
}

/// The value of `com.apple.quicktime.model` in the `meta` of `moov`: `keys`
/// has the names, `ilst` the values by the numbers of their keys.
fn model_of_apple(
    file: &mut (impl Read + Seek),
    start: u64,
    end: u64,
) -> io::Result<Option<String>> {
    const NAME: &[u8] = b"com.apple.quicktime.model";
    let Some((meta, meta_end)) = find_box(file, start, end, b"meta")? else {
        return Ok(None);
    };
    let Some((keys, keys_end)) = find_box(file, meta, meta_end, b"keys")? else {
        return Ok(None);
    };
    file.seek(SeekFrom::Start(keys))?;
    let mut data = Vec::new();
    (file.take((keys_end - keys).min(MAX_KEYS))).read_to_end(&mut data)?;
    // A version and flags, how many there are, then each with its size and
    // its namespace.
    let mut rest = data.get(8..).unwrap_or_default();
    let mut number = 0;
    loop {
        number += 1;
        let Some((size, _)) = rest.split_first_chunk::<4>() else {
            return Ok(None);
        };
        let size = u32::from_be_bytes(*size) as usize;
        let Some(key) = rest.get(8..size) else {
            return Ok(None);
        };
        if key == NAME {
            break;
        }
        rest = &rest[size..];
    }
    let Some((values, values_end)) = find_box(file, meta, meta_end, b"ilst")? else {
        return Ok(None);
    };
    let number = u32::to_be_bytes(number);
    let Some((value, value_end)) = find_box(file, values, values_end, &number)? else {
        return Ok(None);
    };
    match find_box(file, value, value_end, b"data")? {
        // The type of the value and its language come first.
        Some((at, to)) => Ok(text(&read_at(file, at, to)?, 8)),
        None => Ok(None),
    }
}

/// The text in `data` after `from` bytes, up to a zero: none when it is
/// empty or no text.
fn text(data: &[u8], from: usize) -> Option<String> {
    let text = data.get(from..)?.split(|b| *b == 0).next()?;
    let text = str::from_utf8(text).ok()?.trim();
    let right = !text.is_empty() && !text.chars().any(char::is_control);
    right.then(|| text.to_owned())
}

/// The bytes from `start` to `end`, no more than a model takes.
fn read_at(file: &mut (impl Read + Seek), start: u64, end: u64) -> io::Result<Vec<u8>> {
    file.seek(SeekFrom::Start(start))?;
    let mut data = Vec::new();
    (file.take((end - start).min(MAX_MODEL))).read_to_end(&mut data)?;
    Ok(data)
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
                duration: Some(1.92),
                camera: None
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
                duration: None,
                camera: None
            })
        );
        assert!(cut(10).is_err());
    }

    fn camera_of(udta_and_meta: &[u8]) -> Option<String> {
        let moov = boxed(b"moov", &[&mvhd(0, LUMIX), udta_and_meta].concat());
        header_of([boxed(b"ftyp", b"mp42"), moov].concat()).and_then(|h| h.camera)
    }

    fn udta(contents: &[u8]) -> Option<String> {
        camera_of(&boxed(b"udta", contents))
    }

    /// `PANA` of a Lumix S5II: the model after 12 bytes, then much else.
    fn pana(model: &[u8]) -> Vec<u8> {
        let mut data = vec![0xA0, 7, 0x10, 0, 0, 0, 0, 0, 0x78, 0, 0x20, 0];
        data.extend_from_slice(model);
        data.resize(200_000, 0);
        boxed(b"PANA", &data)
    }

    /// `meta` of an iPhone: `keys` with the names, `ilst` with the values.
    fn apple(entries: &[(&[u8], &[u8])]) -> Vec<u8> {
        let mut keys = [0; 4].to_vec();
        keys.extend_from_slice(&(entries.len() as u32).to_be_bytes());
        let mut values = Vec::new();
        for (number, (key, value)) in (1u32..).zip(entries) {
            keys.extend_from_slice(&boxed(b"mdta", key));
            let data = boxed(b"data", &[&[0, 0, 0, 1, 0, 0, 0, 0], *value].concat());
            values.extend_from_slice(&boxed(&number.to_be_bytes(), &data));
        }
        let hdlr = boxed(b"hdlr", &[0; 25]);
        boxed(
            b"meta",
            &[hdlr, boxed(b"keys", &keys), boxed(b"ilst", &values)].concat(),
        )
    }

    /// The file laid out as a Lumix S5II writes it.
    #[test]
    fn a_video_of_a_lumix_names_its_camera() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/film/P1000005.MP4"
        );
        let header = movie_header(&mut std::fs::File::open(path).unwrap()).unwrap();
        let header = header.unwrap();
        assert_eq!(header.camera.as_deref(), Some("DC-S5M2"));
        assert_eq!(header.created, Some(1_792_918_860));
    }

    #[test]
    fn the_camera_is_read_where_each_maker_has_it() {
        assert_eq!(udta(&pana(b"DC-S5M2")).as_deref(), Some("DC-S5M2"));
        let older = [&[0, 1, 2, 3], b"DMC-GH2\0".as_slice(), &[0; 64]].concat();
        assert_eq!(
            udta(&boxed(b"PANA", &older)).as_deref(),
            Some("DMC-GH2"),
            "an older Lumix"
        );
        let mut leica = b"LEICA CAMERA AG".to_vec();
        leica.resize(0x16, 0);
        leica.extend_from_slice(b"LEICA Q2\0");
        assert_eq!(
            udta(&boxed(b"LEIC", &leica)).as_deref(),
            Some("LEICA Q2"),
            "a Leica"
        );
        let text = boxed(b"\xA9mod", b"\0\x09\x15\xC7iPhone 4S");
        assert_eq!(udta(&text).as_deref(), Some("iPhone 4S"), "QuickTime");
        let text = boxed(b"modl", b"\0\0\0\0\x15\xC7SX280 HS\0");
        assert_eq!(udta(&text).as_deref(), Some("SX280 HS"), "3GPP");
        let phone = apple(&[
            (b"com.apple.quicktime.make", b"Apple"),
            (b"com.apple.quicktime.model", b"iPhone 15 Pro"),
            (b"com.apple.quicktime.software", b"18.1"),
        ]);
        assert_eq!(camera_of(&phone).as_deref(), Some("iPhone 15 Pro"));
    }

    #[test]
    fn a_video_that_names_no_camera_has_none_and_keeps_its_time() {
        // Other data, a model that is no text, an empty one.
        assert_eq!(udta(&boxed(b"PANA", &[0; 200])), None);
        assert_eq!(udta(&pana(b"\x01\x02\x03\x04\x05\x06\x07")), None);
        assert_eq!(udta(&pana(b"\xFF\xD8\xFF\xE1\0\0")), None);
        assert_eq!(udta(&boxed(b"\xA9mod", b"\0\0\x15\xC7")), None);
        assert_eq!(
            camera_of(&apple(&[(b"com.apple.quicktime.make", b"Apple")])),
            None
        );
        assert_eq!(camera_of(&[]), None);
        // Cut short, or a size that cannot be: no model, and still the time.
        let mut broken = apple(&[(b"com.apple.quicktime.model", b"iPhone 15")]);
        let keys = broken.windows(4).position(|w| w == b"keys").unwrap();
        broken[keys + 12..keys + 16].copy_from_slice(&u32::MAX.to_be_bytes());
        let cut = &pana(b"DC-S5M2")[..10];
        for bad in [&boxed(b"udta", cut)[..], &broken, &boxed(b"udta", b"x")] {
            let moov = boxed(b"moov", &[&mvhd(0, LUMIX), bad].concat());
            let header = header_of(moov).unwrap();
            assert_eq!((header.created, header.camera), (Some(1_791_538_633), None));
        }
    }

    /// The preview in the data of the maker, 2 MB of it, is not read.
    #[test]
    fn only_a_little_of_a_video_is_read_for_its_camera() {
        struct Counted(Cursor<Vec<u8>>, usize);
        impl Read for Counted {
            fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
                let n = self.0.read(out)?;
                self.1 += n;
                Ok(n)
            }
        }
        impl Seek for Counted {
            fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
                self.0.seek(to)
            }
        }
        let moov = boxed(
            b"moov",
            &[mvhd(0, LUMIX), boxed(b"udta", &pana(b"DC-S5M2"))].concat(),
        );
        let mut file = Counted(Cursor::new(moov), 0);
        let header = movie_header(&mut file).unwrap().unwrap();
        assert_eq!(header.camera.as_deref(), Some("DC-S5M2"));
        assert!(file.1 < 512, "{} bytes", file.1);
    }
}
