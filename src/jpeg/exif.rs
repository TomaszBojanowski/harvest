// SPDX-License-Identifier: GPL-3.0-or-later
// From Kadr: src/jpeg/exif.rs (e79beaa), adapted: items are pub(crate).

//! EXIF values read straight from the APP1 segment, without Exiv2.

use super::ifd::Tiff;

const TAG_ORIENTATION: u16 = 0x0112;

/// EXIF orientation (1–8) from IFD0 of the TIFF data in an APP1 "Exif"
/// segment. `None` when missing or invalid.
pub(crate) fn orientation(exif_tiff: &[u8]) -> Option<u8> {
    let tiff = Tiff::parse(exif_tiff)?;
    let value = tiff.first_ifd()?.find(TAG_ORIENTATION)?.first_uint(&tiff)?;
    u8::try_from(value).ok().filter(|v| (1..=8).contains(v))
}

#[cfg(test)]
mod tests {
    use super::super::testutil::{IfdEntry, Order, tiff, tiff_with_orientation};
    use super::*;

    #[test]
    fn reads_all_valid_values_in_both_orders() {
        for order in [Order::Little, Order::Big] {
            for value in 1..=8 {
                assert_eq!(
                    orientation(&tiff_with_orientation(order, value)),
                    Some(value as u8)
                );
            }
        }
    }

    #[test]
    fn rejects_invalid_values() {
        assert_eq!(orientation(&tiff_with_orientation(Order::Little, 0)), None);
        assert_eq!(orientation(&tiff_with_orientation(Order::Big, 9)), None);
    }

    #[test]
    fn accepts_long_type() {
        let data = tiff(Order::Little, &[IfdEntry::long(TAG_ORIENTATION, 6)]);
        assert_eq!(orientation(&data), Some(6));
    }

    #[test]
    fn missing_tag_or_garbage_gives_none() {
        let data = tiff(Order::Big, &[IfdEntry::short(0x0110, 3)]);
        assert_eq!(orientation(&data), None);
        assert_eq!(orientation(b"garbage"), None);
        assert_eq!(orientation(&[]), None);
    }

    #[test]
    fn truncated_tiff_never_panics() {
        let data = tiff_with_orientation(Order::Little, 6);
        for len in 0..data.len() {
            let _ = orientation(&data[..len]);
        }
    }
}
