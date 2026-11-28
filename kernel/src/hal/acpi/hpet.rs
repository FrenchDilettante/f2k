//! The high precision event timer table (`HPET`): the event timer block's registers and what its
//! capabilities word says of it. The first table describes the block a PC's HAL uses (Windows XP's
//! halmacpi takes the HPET for its clock source; Windows 2000's had none, and the timer slice
//! decides how F2K uses it).

use super::sdt::{GenericAddress, Table, TableError, HEADER_LEN};

/// The table's signature.
pub const SIGNATURE: &[u8; 4] = b"HPET";
/// The table's length.
pub const LEN: usize = HEADER_LEN + 20;

/// The table, copied.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hpet {
    /// The event timer block id: the capabilities register's low 32 bits.
    pub block_id: u32,
    /// The block's registers (memory space).
    pub base: GenericAddress,
    /// The HPET's sequence number.
    pub number: u8,
    /// The smallest periodic tick, in main counter ticks.
    pub minimum_tick: u16,
    pub page_protection: u8,
}

impl Hpet {
    /// The table's contents.
    pub fn parse(table: &Table) -> Result<Hpet, TableError> {
        let short = TableError::TooShort;
        Ok(Hpet {
            block_id: table.read(36).ok_or(short)?,
            base: GenericAddress::read(table, 40).ok_or(short)?,
            number: table.read(52).ok_or(short)?,
            minimum_tick: table.read(53).ok_or(short)?,
            page_protection: table.read(55).ok_or(short)?,
        })
    }

    /// The comparators (timers) the block has.
    pub fn comparators(&self) -> u32 {
        ((self.block_id >> 8) & 0x1F) + 1
    }

    /// Whether the main counter is 64 bits wide.
    pub fn counter_64_bit(&self) -> bool {
        self.block_id & (1 << 13) != 0
    }

    /// Whether the block can take over IRQ 0 and IRQ 8 (legacy replacement routing).
    pub fn legacy_replacement(&self) -> bool {
        self.block_id & (1 << 15) != 0
    }

    /// The PCI vendor id of the block's maker.
    pub fn vendor(&self) -> u16 {
        (self.block_id >> 16) as u16
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hal::acpi::sdt::tests::table;
    use crate::hal::acpi::sdt::AddressSpace;

    /// QEMU's block: vendor 0x8086, three comparators, 64 bits, legacy replacement.
    #[test]
    fn the_capabilities_word_reads() {
        let mut body = 0x8086_A201u32.to_le_bytes().to_vec();
        body.extend([0, 0, 0, 0]);
        body.extend(0xFED0_0000u64.to_le_bytes());
        body.extend([0, 0x80, 0, 0]);
        let bytes = table(SIGNATURE, 1, &body);
        let hpet = Hpet::parse(&Table::new(&bytes, LEN).unwrap()).unwrap();
        assert_eq!(
            (hpet.base.space, hpet.base.address),
            (AddressSpace::Memory, 0xFED0_0000)
        );
        assert_eq!((hpet.comparators(), hpet.vendor()), (3, 0x8086));
        assert!(hpet.counter_64_bit() && hpet.legacy_replacement());
        assert_eq!((hpet.number, hpet.minimum_tick), (0, 0x80));
        assert_eq!(
            Table::new(&bytes[..50], LEN).unwrap_err(),
            TableError::Truncated
        );
    }
}
