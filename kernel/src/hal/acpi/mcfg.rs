//! The PCI Express memory-mapped configuration table (`MCFG`): each PCI segment's ECAM window
//! and the buses it decodes. Windows 2000 read PCI configuration space through ports 0xCF8/0xCFC
//! only; the table is kept for the PCI slices' extended configuration space.

use rtl::array_vec::ArrayVec;

use super::sdt::{Table, TableError, HEADER_LEN};

/// The table's signature.
pub const SIGNATURE: &[u8; 4] = b"MCFG";
/// The fixed part: the header and 8 reserved bytes.
pub const FIXED_LEN: usize = HEADER_LEN + 8;
/// One allocation entry's length.
const ENTRY_LEN: usize = 16;
/// Allocations kept.
pub const SEGMENT_LIMIT: usize = 16;

/// One ECAM window: `base` decodes buses `start_bus..=end_bus` of PCI segment `segment`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Segment {
    pub base: u64,
    pub segment: u16,
    pub start_bus: u8,
    pub end_bus: u8,
}

/// The table, copied.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Mcfg {
    pub segments: ArrayVec<Segment, SEGMENT_LIMIT>,
    /// Entries past [`SEGMENT_LIMIT`].
    pub dropped: u32,
}

impl Mcfg {
    /// The table's contents: one entry per 16 bytes after the fixed part; a part entry at the end
    /// refuses the table.
    pub fn parse(table: &Table) -> Result<Mcfg, TableError> {
        use rtl::pod::Pod;
        let bytes = table.bytes().get(FIXED_LEN..).ok_or(TableError::TooShort)?;
        let (entries, part) = bytes.as_chunks::<ENTRY_LEN>();
        if !part.is_empty() {
            return Err(TableError::Malformed);
        }
        let mut mcfg = Mcfg::default();
        for entry in entries {
            let segment = Segment {
                base: u64::read_from(entry, 0).ok_or(TableError::Malformed)?,
                segment: u16::read_from(entry, 8).ok_or(TableError::Malformed)?,
                start_bus: entry[10],
                end_bus: entry[11],
            };
            if mcfg.segments.try_push(segment).is_err() {
                mcfg.dropped += 1;
            }
        }
        Ok(mcfg)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hal::acpi::sdt::tests::table;

    /// One window per entry; a part entry refuses the table.
    #[test]
    fn entries_read_whole() {
        let mut body = std::vec![0u8; 8];
        body.extend(0xB000_0000u64.to_le_bytes());
        body.extend([0, 0, 0, 0xFF, 0, 0, 0, 0]);
        let bytes = table(SIGNATURE, 1, &body);
        let mcfg = Mcfg::parse(&Table::new(&bytes, FIXED_LEN).unwrap()).unwrap();
        assert_eq!(
            mcfg.segments[..],
            [Segment {
                base: 0xB000_0000,
                segment: 0,
                start_bus: 0,
                end_bus: 0xFF
            }]
        );
        body.extend([0; 4]);
        let bytes = table(SIGNATURE, 1, &body);
        assert_eq!(
            Mcfg::parse(&Table::new(&bytes, FIXED_LEN).unwrap()),
            Err(TableError::Malformed)
        );
    }
}
