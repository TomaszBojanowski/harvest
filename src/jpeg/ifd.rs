// SPDX-License-Identifier: GPL-3.0-or-later
// From Kadr: src/jpeg/ifd.rs (e79beaa), adapted: items are pub(crate).

//! Reading TIFF-structured data (image file directories), as used by EXIF
//! and by the MPF index. Every access is bounds-checked.

/// Upper bound on entries in one directory; real files have a few dozen.
const MAX_ENTRIES: u16 = 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ByteOrder {
    Little,
    Big,
}

impl ByteOrder {
    pub(super) fn u16(self, b: [u8; 2]) -> u16 {
        match self {
            Self::Little => u16::from_le_bytes(b),
            Self::Big => u16::from_be_bytes(b),
        }
    }

    pub(super) fn u32(self, b: [u8; 4]) -> u32 {
        match self {
            Self::Little => u32::from_le_bytes(b),
            Self::Big => u32::from_be_bytes(b),
        }
    }
}

/// TIFF data starting with the byte-order mark (`II*\0` or `MM\0*`).
#[derive(Debug, Clone, Copy)]
pub(super) struct Tiff<'a> {
    data: &'a [u8],
    order: ByteOrder,
}

impl<'a> Tiff<'a> {
    pub(super) fn parse(data: &'a [u8]) -> Option<Self> {
        let order = match data.get(0..4)? {
            [b'I', b'I', 42, 0] => ByteOrder::Little,
            [b'M', b'M', 0, 42] => ByteOrder::Big,
            _ => return None,
        };
        Some(Self { data, order })
    }

    pub(super) fn order(&self) -> ByteOrder {
        self.order
    }

    pub(super) fn bytes(&self, offset: usize, len: usize) -> Option<&'a [u8]> {
        self.data.get(offset..offset.checked_add(len)?)
    }

    pub(super) fn u16_at(&self, offset: usize) -> Option<u16> {
        Some(self.order.u16(self.bytes(offset, 2)?.try_into().ok()?))
    }

    pub(super) fn u32_at(&self, offset: usize) -> Option<u32> {
        Some(self.order.u32(self.bytes(offset, 4)?.try_into().ok()?))
    }

    /// The first directory (IFD0).
    pub(super) fn first_ifd(&self) -> Option<Ifd<'a>> {
        self.ifd_at(self.u32_at(4)?)
    }

    pub(super) fn ifd_at(&self, offset: u32) -> Option<Ifd<'a>> {
        let offset = usize::try_from(offset).ok()?;
        let count = self.u16_at(offset)?;
        if count > MAX_ENTRIES {
            return None;
        }
        // The whole entry table must be inside the data.
        self.bytes(offset + 2, usize::from(count) * 12)?;
        Some(Ifd {
            tiff: *self,
            offset,
            count,
        })
    }
}

#[derive(Debug, Clone, Copy)]
pub(super) struct Ifd<'a> {
    tiff: Tiff<'a>,
    offset: usize,
    count: u16,
}

impl<'a> Ifd<'a> {
    pub(super) fn entries(&self) -> impl Iterator<Item = Entry> + '_ {
        (0..usize::from(self.count)).filter_map(move |i| {
            let at = self.offset + 2 + i * 12;
            Some(Entry {
                tag: self.tiff.u16_at(at)?,
                field_type: self.tiff.u16_at(at + 2)?,
                count: self.tiff.u32_at(at + 4)?,
                value_at: at + 8,
            })
        })
    }

    pub(super) fn find(&self, tag: u16) -> Option<Entry> {
        self.entries().find(|e| e.tag == tag)
    }
}

/// One 12-byte directory entry.
#[derive(Debug, Clone, Copy)]
pub(super) struct Entry {
    pub(crate) tag: u16,
    pub(crate) field_type: u16,
    pub(crate) count: u32,
    /// Position of the 4-byte value field: the value itself when it fits,
    /// otherwise the offset of the value.
    value_at: usize,
}

pub(super) const TYPE_SHORT: u16 = 3;
pub(super) const TYPE_LONG: u16 = 4;

impl Entry {
    fn type_size(&self) -> Option<usize> {
        match self.field_type {
            1 | 2 | 6 | 7 => Some(1), // BYTE, ASCII, SBYTE, UNDEFINED
            3 | 8 => Some(2),         // SHORT, SSHORT
            4 | 9 | 11 => Some(4),    // LONG, SLONG, FLOAT
            5 | 10 | 12 => Some(8),   // RATIONAL, SRATIONAL, DOUBLE
            _ => None,
        }
    }

    /// Raw bytes of the value, wherever they are stored.
    pub(super) fn data<'a>(&self, tiff: &Tiff<'a>) -> Option<&'a [u8]> {
        let len = self
            .type_size()?
            .checked_mul(usize::try_from(self.count).ok()?)?;
        if len <= 4 {
            tiff.bytes(self.value_at, len)
        } else {
            let offset = usize::try_from(tiff.u32_at(self.value_at)?).ok()?;
            tiff.bytes(offset, len)
        }
    }

    /// First value of a SHORT or LONG entry.
    pub(super) fn first_uint(&self, tiff: &Tiff<'_>) -> Option<u32> {
        if self.count == 0 {
            return None;
        }
        match self.field_type {
            TYPE_SHORT => tiff.u16_at(self.value_at).map(u32::from),
            TYPE_LONG => tiff.u32_at(self.value_at),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::testutil::{IfdEntry, Order, tiff};
    use super::*;

    #[test]
    fn rejects_bad_headers() {
        assert!(Tiff::parse(b"").is_none());
        assert!(Tiff::parse(b"II*").is_none());
        assert!(Tiff::parse(b"XX*\0\0\0\0\0").is_none());
        assert!(Tiff::parse(b"MM*\0\0\0\0\0").is_none());
    }

    #[test]
    fn reads_inline_and_offset_values_in_both_orders() {
        for order in [Order::Little, Order::Big] {
            let data = tiff(
                order,
                &[
                    IfdEntry::short(0x0112, 8),
                    IfdEntry::undefined(0xB002, (0u8..20).collect()),
                ],
            );
            let t = Tiff::parse(&data).unwrap();
            let ifd = t.first_ifd().unwrap();
            assert_eq!(ifd.find(0x0112).unwrap().first_uint(&t), Some(8));
            let long = ifd.find(0xB002).unwrap().data(&t).unwrap();
            assert_eq!(long, &(0u8..20).collect::<Vec<_>>()[..]);
            assert!(ifd.find(0x1234).is_none());
        }
    }

    #[test]
    fn rejects_out_of_range_offsets() {
        let mut data = tiff(Order::Little, &[IfdEntry::undefined(0xB002, vec![1; 32])]);
        // Point the value offset far beyond the data.
        let entry_value = 8 + 2 + 8;
        data[entry_value..entry_value + 4].copy_from_slice(&0xFFFF_FF00u32.to_le_bytes());
        let t = Tiff::parse(&data).unwrap();
        let ifd = t.first_ifd().unwrap();
        assert!(ifd.find(0xB002).unwrap().data(&t).is_none());

        // IFD offset beyond the data.
        let mut data = tiff(Order::Little, &[IfdEntry::short(0x0112, 1)]);
        data[4..8].copy_from_slice(&1000u32.to_le_bytes());
        assert!(Tiff::parse(&data).unwrap().first_ifd().is_none());
    }

    #[test]
    fn huge_counts_do_not_overflow() {
        let mut data = tiff(Order::Big, &[IfdEntry::undefined(0xB002, vec![0; 8])]);
        let count_at = 8 + 2 + 4;
        data[count_at..count_at + 4].copy_from_slice(&u32::MAX.to_be_bytes());
        let t = Tiff::parse(&data).unwrap();
        assert!(
            t.first_ifd()
                .unwrap()
                .find(0xB002)
                .unwrap()
                .data(&t)
                .is_none()
        );
    }
}
