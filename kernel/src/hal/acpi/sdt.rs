//! The system description tables' common shape: the 36-byte header every ACPI table but the FACS
//! starts with, the checksum that covers the whole table, the root tables' address lists (the
//! RSDT's 32-bit entries, the XSDT's 64-bit ones) and the generic address structure the FADT and
//! the HPET table name their registers with.
//!
//! A [`Table`] is a table checked: its header read, its bytes as long as the header says, their sum
//! zero. Nothing is read from a table that fails.

use rtl::pod::Pod;

/// The header's length; the shortest table is this long.
pub const HEADER_LEN: usize = 36;

/// A table's four-character signature (`b"APIC"`, `b"FACP"`…).
pub type Signature = [u8; 4];

/// The header every system description table starts with.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Header {
    pub signature: Signature,
    /// The table's length in bytes, the header's included.
    pub length: u32,
    pub revision: u8,
    pub oem_id: [u8; 6],
    pub oem_table_id: [u8; 8],
    pub oem_revision: u32,
}

impl Header {
    /// The header at the start of `bytes`; none when they are shorter than one.
    pub fn parse(bytes: &[u8]) -> Option<Header> {
        Some(Header {
            signature: <[u8; 4]>::read_from(bytes, 0)?,
            length: u32::read_from(bytes, 4)?,
            revision: *bytes.get(8)?,
            oem_id: <[u8; 6]>::read_from(bytes, 10)?,
            oem_table_id: <[u8; 8]>::read_from(bytes, 16)?,
            oem_revision: u32::read_from(bytes, 24)?,
        })
    }
}

/// Why a table was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TableError {
    /// The header's length is shorter than the header, or than the table's type needs.
    TooShort,
    /// Fewer bytes could be read than the header's length.
    Truncated,
    /// The bytes do not sum to zero.
    Checksum,
    /// A structure inside the table runs past its end or is shorter than its type.
    Malformed,
    /// The table is longer than the kernel reads ([`super::tables::TABLE_LIMIT`]).
    TooLong,
    /// The address cannot be mapped: above 4 GiB (no PAE yet), or no room in the MMIO region.
    Unreachable,
}

impl TableError {
    /// The report's words for it.
    pub fn describe(self) -> &'static str {
        match self {
            TableError::TooShort => "too short",
            TableError::Truncated => "truncated",
            TableError::Checksum => "bad checksum",
            TableError::Malformed => "malformed",
            TableError::TooLong => "too long",
            TableError::Unreachable => "unreachable",
        }
    }
}

/// Whether `bytes` sum to zero, modulo 256: every ACPI checksum's rule.
pub fn sums_to_zero(bytes: &[u8]) -> bool {
    bytes.iter().fold(0u8, |sum, &byte| sum.wrapping_add(byte)) == 0
}

/// A table that passed its checks: `bytes` is exactly the header's length, and sums to zero.
#[derive(Clone, Copy, Debug)]
pub struct Table<'a> {
    pub header: Header,
    bytes: &'a [u8],
}

impl<'a> Table<'a> {
    /// The table at the start of `bytes` (which may run on past it), checked: a header, a length
    /// at least `min_len` (and the header's), the bytes all there, the checksum good.
    pub fn new(bytes: &'a [u8], min_len: usize) -> Result<Table<'a>, TableError> {
        let header = Header::parse(bytes).ok_or(TableError::Truncated)?;
        let length = header.length as usize;
        if length < HEADER_LEN.max(min_len) {
            return Err(TableError::TooShort);
        }
        let bytes = bytes.get(..length).ok_or(TableError::Truncated)?;
        if !sums_to_zero(bytes) {
            return Err(TableError::Checksum);
        }
        Ok(Table { header, bytes })
    }

    /// The whole table, its header included.
    pub fn bytes(&self) -> &'a [u8] {
        self.bytes
    }

    /// The `T` at `offset` from the table's start; none past its end.
    pub fn read<T: Pod>(&self, offset: usize) -> Option<T> {
        T::read_from(self.bytes, offset)
    }
}

/// The physical addresses a root table lists: the RSDT's 32-bit entries or, `wide`, the XSDT's
/// 64-bit ones, after the header. A null entry is passed over; a part entry at the end is dropped.
pub fn root_entries<'a>(table: &Table<'a>, wide: bool) -> impl Iterator<Item = u64> + 'a {
    let width = if wide { 8 } else { 4 };
    table.bytes()[HEADER_LEN..]
        .chunks_exact(width)
        .map(move |entry| {
            if wide {
                u64::read_from(entry, 0).unwrap_or(0)
            } else {
                u64::from(u32::read_from(entry, 0).unwrap_or(0))
            }
        })
        .filter(|&address| address != 0)
}

/// The address space a generic address names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AddressSpace {
    Memory,
    Io,
    PciConfig,
    Other(u8),
}

/// The generic address structure: a register in memory, the I/O port space or PCI configuration
/// space, 12 bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GenericAddress {
    pub space: AddressSpace,
    pub bit_width: u8,
    pub bit_offset: u8,
    pub access_size: u8,
    pub address: u64,
}

impl GenericAddress {
    /// Its length in a table.
    pub const LEN: usize = 12;

    /// The structure at `offset` in `table`; none when the table is cut before its end.
    pub fn read(table: &Table, offset: usize) -> Option<GenericAddress> {
        Some(GenericAddress {
            space: match table.read::<u8>(offset)? {
                0 => AddressSpace::Memory,
                1 => AddressSpace::Io,
                2 => AddressSpace::PciConfig,
                other => AddressSpace::Other(other),
            },
            bit_width: table.read(offset + 1)?,
            bit_offset: table.read(offset + 2)?,
            access_size: table.read(offset + 3)?,
            address: table.read(offset + 4)?,
        })
    }

    /// A port in the I/O space, as ACPI 1.0's FADT names its blocks: `bits` wide.
    pub fn port(port: u32, bits: u8) -> GenericAddress {
        GenericAddress {
            space: AddressSpace::Io,
            bit_width: bits,
            bit_offset: 0,
            access_size: 0,
            address: u64::from(port),
        }
    }
}

impl core::fmt::Display for GenericAddress {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self.space {
            AddressSpace::Memory => write!(f, "memory {:#x}", self.address)?,
            AddressSpace::Io => write!(f, "io {:#x}", self.address)?,
            AddressSpace::PciConfig => write!(f, "pci-config {:#x}", self.address)?,
            AddressSpace::Other(space) => write!(f, "space {space} {:#x}", self.address)?,
        }
        if self.space == AddressSpace::Memory && self.address > u64::from(u32::MAX) {
            f.write_str(" (above 4 GiB)")?;
        }
        Ok(())
    }
}

/// Text from a table's fixed-width field, up to its first NUL, trailing spaces kept: the OEM ids.
pub fn field_text(bytes: &[u8]) -> &str {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    core::str::from_utf8(&bytes[..end]).unwrap_or("?")
}

#[cfg(test)]
pub(super) mod tests {
    use std::vec::Vec;

    use super::*;

    /// A table of `signature` around `body`, its length and checksum set.
    pub fn table(signature: &[u8; 4], revision: u8, body: &[u8]) -> Vec<u8> {
        let mut bytes = Vec::from(&signature[..]);
        bytes.extend(((HEADER_LEN + body.len()) as u32).to_le_bytes());
        bytes.extend([revision, 0]);
        bytes.extend(b"F2KOEMF2KTABLE");
        bytes.extend(1u32.to_le_bytes());
        bytes.extend(b"F2K ");
        bytes.extend(1u32.to_le_bytes());
        bytes.extend(body);
        fix_checksum(&mut bytes);
        bytes
    }

    /// Set a table's checksum byte (offset 9) so it sums to zero.
    pub fn fix_checksum(bytes: &mut [u8]) {
        bytes[9] = 0;
        let sum = bytes.iter().fold(0u8, |sum, &b| sum.wrapping_add(b));
        bytes[9] = sum.wrapping_neg();
    }

    /// A table passes on its header's length, its bytes and its sum; it fails each one alone.
    #[test]
    fn a_table_is_checked_whole() {
        let bytes = table(b"TEST", 1, &[1, 2, 3, 4]);
        let mut longer = bytes.clone();
        longer.extend([0xAA; 8]);
        let checked = Table::new(&longer, 0).unwrap();
        assert_eq!(checked.header.signature, *b"TEST");
        assert_eq!(checked.bytes().len(), 40, "cut at the header's length");
        assert_eq!(checked.read::<u32>(36), Some(0x0403_0201));
        assert_eq!(checked.read::<u32>(37), None);

        assert_eq!(
            Table::new(&bytes[..39], 0).unwrap_err(),
            TableError::Truncated
        );
        assert_eq!(
            Table::new(&bytes[..20], 0).unwrap_err(),
            TableError::Truncated
        );
        assert_eq!(Table::new(&bytes, 44).unwrap_err(), TableError::TooShort);
        let mut bad = bytes.clone();
        bad[36] ^= 1;
        assert_eq!(Table::new(&bad, 0).unwrap_err(), TableError::Checksum);
        let mut short = bytes.clone();
        short[4] = 20;
        assert_eq!(Table::new(&short, 0).unwrap_err(), TableError::TooShort);
    }

    /// The root tables' lists: 32-bit or 64-bit entries, nulls passed over, a part entry dropped.
    #[test]
    fn root_entries_read_both_widths() {
        let mut body = Vec::new();
        for entry in [0x1000u32, 0, 0x2000] {
            body.extend(entry.to_le_bytes());
        }
        body.extend([0xFF; 2]);
        let rsdt = table(b"RSDT", 1, &body);
        let rsdt = Table::new(&rsdt, 0).unwrap();
        assert_eq!(
            root_entries(&rsdt, false).collect::<Vec<_>>(),
            [0x1000, 0x2000]
        );
        let mut body = Vec::new();
        for entry in [0x1_0000_1000u64, 0x3000] {
            body.extend(entry.to_le_bytes());
        }
        let xsdt = table(b"XSDT", 1, &body);
        let xsdt = Table::new(&xsdt, 0).unwrap();
        assert_eq!(
            root_entries(&xsdt, true).collect::<Vec<_>>(),
            [0x1_0000_1000, 0x3000]
        );
    }

    /// A generic address reads its space, widths and 64-bit address, and says when it lies above
    /// 4 GiB.
    #[test]
    fn a_generic_address_reads_and_prints() {
        let mut body = std::vec![0u8, 64, 0, 1];
        body.extend(0x1_FED0_0000u64.to_le_bytes());
        let bytes = table(b"TEST", 1, &body);
        let address = GenericAddress::read(&Table::new(&bytes, 0).unwrap(), 36).unwrap();
        assert_eq!(address.space, AddressSpace::Memory);
        assert_eq!(address.bit_width, 64);
        assert_eq!(
            std::format!("{address}"),
            "memory 0x1fed00000 (above 4 GiB)"
        );
        assert_eq!(
            std::format!("{}", GenericAddress::port(0x608, 32)),
            "io 0x608"
        );
        assert_eq!(field_text(b"BOCHS \0\0"), "BOCHS ");
    }
}
