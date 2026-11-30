//! MSI-X: the capability's parsing and control, and the programming helpers for its table.
//!
//! The capability (ID 0x11): message control at +2 (bits 10-0 the table size minus one, bit 14
//! the function mask, bit 15 enable), the table's BAR indicator and offset at +4, the pending
//! bit array's at +8 (the BAR indicator in bits 2-0, a dword-aligned offset in the rest). The
//! table sits in a memory BAR: 16 bytes per entry (address low, address high, data, vector
//! control with its mask bit 0); the pending bit array one bit per entry, in quadwords.
//!
//! The table is MMIO, reached through the [`MsixRegisters`] seam: the owning driver maps the
//! BAR range [`MsixRegion::locate`] names and hands its view over. As with MSI, nothing here
//! enables a function's messages or its bus mastering.

use super::bar::{Bar, BusAddress};
use super::caps::{find_capability, CAP_MSIX};
use super::config::{ConfigIo, Function};
use super::msi::{MsiError, MsiMessage};

const CONTROL_TABLE_SIZE_MASK: u16 = 0x07FF;
const CONTROL_FUNCTION_MASK: u16 = 1 << 14;
const CONTROL_ENABLE: u16 = 1 << 15;
const BIR_MASK: u32 = 0x7;

/// One table entry's bytes, and its registers' offsets in it.
const ENTRY_BYTES: u32 = 16;
const ENTRY_ADDRESS_LOW: u32 = 0x0;
const ENTRY_ADDRESS_HIGH: u32 = 0x4;
const ENTRY_DATA: u32 = 0x8;
const ENTRY_VECTOR_CONTROL: u32 = 0xC;
const VECTOR_CONTROL_MASKED: u32 = 1 << 0;

/// The dword registers of a mapped MSI-X table or pending bit array, by byte offset.
pub trait MsixRegisters {
    fn read_dword(&mut self, offset: u32) -> u32;
    fn write_dword(&mut self, offset: u32, value: u32);
}

/// Where the table or the pending bit array lives: a BAR slot and an offset into it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct MsixRegion {
    pub bir: u8,
    pub offset: u32,
}

impl MsixRegion {
    fn decode(register: u32) -> Self {
        MsixRegion {
            bir: (register & BIR_MASK) as u8,
            offset: register & !BIR_MASK,
        }
    }

    /// The region's bus address, from the function's decoded BARs: `None` for a BAR indicator
    /// past the six slots or naming a slot that is no memory BAR (a 64-bit BAR's indicator names
    /// its low slot).
    pub fn locate(&self, bars: &[Bar; 6]) -> Option<BusAddress> {
        match bars.get(self.bir as usize)? {
            Bar::Memory { base, size, .. } if (self.offset as u64) < *size => {
                Some(BusAddress::new(base.get() + self.offset as u64))
            }
            _ => None,
        }
    }
}

/// A function's MSI-X capability, as it reads.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct MsiX {
    pub function: Function,
    pub offset: u8,
    pub control: u16,
    pub table: MsixRegion,
    pub pba: MsixRegion,
}

impl MsiX {
    /// The function's MSI-X capability, if its capability list has one.
    pub fn read<C: ConfigIo>(cfg: &mut C, function: Function) -> Option<MsiX> {
        let offset = find_capability(cfg, function, CAP_MSIX)?;
        let control = (cfg.read_config(function.reg(offset)) >> 16) as u16;
        Some(MsiX {
            function,
            offset,
            control,
            table: MsixRegion::decode(cfg.read_config(function.reg(offset + 4))),
            pba: MsixRegion::decode(cfg.read_config(function.reg(offset + 8))),
        })
    }

    /// The table's entries: 1 to 2048.
    pub fn table_size(&self) -> u16 {
        (self.control & CONTROL_TABLE_SIZE_MASK) + 1
    }

    /// The table's length in bytes.
    pub fn table_bytes(&self) -> u32 {
        self.table_size() as u32 * ENTRY_BYTES
    }

    /// The pending bit array's length in bytes: a bit per entry, in whole quadwords.
    pub fn pba_bytes(&self) -> u32 {
        (self.table_size() as u32).div_ceil(64) * 8
    }

    pub fn is_enabled(&self) -> bool {
        self.control & CONTROL_ENABLE != 0
    }

    pub fn is_function_masked(&self) -> bool {
        self.control & CONTROL_FUNCTION_MASK != 0
    }

    /// Set or clear the enable bit.
    pub fn set_enabled<C: ConfigIo>(&mut self, cfg: &mut C, enable: bool) {
        self.write_control(cfg, CONTROL_ENABLE, enable);
    }

    /// Set or clear the function mask, which masks every entry whatever its own mask bit.
    pub fn set_function_masked<C: ConfigIo>(&mut self, cfg: &mut C, masked: bool) {
        self.write_control(cfg, CONTROL_FUNCTION_MASK, masked);
    }

    /// Program entry `index` with `message`, leaving it masked: the entry is masked first, so
    /// the function never sends a half-written message. [`MsiX::set_entry_masked`] unmasks it.
    pub fn write_entry<T: MsixRegisters>(
        &self,
        table: &mut T,
        index: u16,
        message: MsiMessage,
    ) -> Result<(), MsiError> {
        let entry = self.entry(index)?;
        self.mask(table, entry, true);
        table.write_dword(entry + ENTRY_ADDRESS_LOW, message.address as u32 & !0x3);
        table.write_dword(entry + ENTRY_ADDRESS_HIGH, (message.address >> 32) as u32);
        table.write_dword(entry + ENTRY_DATA, message.data);
        Ok(())
    }

    /// Mask or unmask entry `index`.
    pub fn set_entry_masked<T: MsixRegisters>(
        &self,
        table: &mut T,
        index: u16,
        masked: bool,
    ) -> Result<(), MsiError> {
        let entry = self.entry(index)?;
        self.mask(table, entry, masked);
        Ok(())
    }

    /// Whether entry `index` has a message pending, from the mapped pending bit array.
    pub fn is_pending<T: MsixRegisters>(&self, pba: &mut T, index: u16) -> Result<bool, MsiError> {
        self.entry(index)?;
        let bits = pba.read_dword(index as u32 / 32 * 4);
        Ok(bits & 1 << (index % 32) != 0)
    }

    fn entry(&self, index: u16) -> Result<u32, MsiError> {
        if index < self.table_size() {
            Ok(index as u32 * ENTRY_BYTES)
        } else {
            Err(MsiError::Index)
        }
    }

    /// Read-modify-write the vector control: its other bits are reserved and kept.
    fn mask<T: MsixRegisters>(&self, table: &mut T, entry: u32, masked: bool) {
        let at = entry + ENTRY_VECTOR_CONTROL;
        let control = table.read_dword(at);
        let control = if masked {
            control | VECTOR_CONTROL_MASKED
        } else {
            control & !VECTOR_CONTROL_MASKED
        };
        table.write_dword(at, control);
    }

    /// Read-modify-write message control's `bit`, refreshing the copy kept; the table size bits
    /// are read-only and the ID and next bytes beside them too.
    fn write_control<C: ConfigIo>(&mut self, cfg: &mut C, bit: u16, set: bool) {
        let at = self.function.reg(self.offset);
        let header = cfg.read_config(at);
        let control = (header >> 16) as u16;
        self.control = if set { control | bit } else { control & !bit };
        cfg.write_config(at, (self.control as u32) << 16 | header & 0xFFFF);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hw::pci::msi::{Delivery, Destination};
    use crate::hw::pci::testkit::*;

    const F: Function = Function::new(0, 6, 0);

    /// A mapped table or array: its dwords, a log of the writes in order.
    struct Mapped {
        dwords: std::vec::Vec<u32>,
        writes: std::vec::Vec<(u32, u32)>,
    }

    impl Mapped {
        fn new(bytes: u32) -> Self {
            Mapped {
                dwords: std::vec![0; bytes as usize / 4],
                writes: std::vec::Vec::new(),
            }
        }
    }

    impl MsixRegisters for Mapped {
        fn read_dword(&mut self, offset: u32) -> u32 {
            self.dwords[offset as usize / 4]
        }

        fn write_dword(&mut self, offset: u32, value: u32) {
            self.writes.push((offset, value));
            self.dwords[offset as usize / 4] = value;
        }
    }

    /// An xHCI-like function: MSI-X at 0x70 with eight entries, the table at BAR0 + 0x3000 and
    /// the pending bit array at BAR0 + 0x3080; BAR0 is 64-bit, 64 KiB above 4 GiB.
    fn device() -> SimConfig {
        let mut sim = SimConfig::new();
        program_device(&mut sim, 0, 6, 0, 0x1B36, 0x000D, 0x01, 0x0C0330, 0x00);
        set_bar(&mut sim, 0, 6, 0, 0, 0x0001_0004, 0xFFFF_0004);
        set_bar(&mut sim, 0, 6, 0, 1, 0x2, 0xFFFF_FFFF);
        set_capabilities(&mut sim, 0, 6, 0, 0x70);
        set_capability(&mut sim, 0, 6, 0, 0x70, CAP_MSIX, 0x00, 0x0007);
        sim.set(0, 6, 0, 0x74, 0x0000_3000);
        sim.set(0, 6, 0, 0x78, 0x0000_3080);
        sim
    }

    /// The capability parses: the table size, its region and the pending array's, both
    /// located through the BARs (the 64-bit BAR's indicator names its low slot); a region in no
    /// memory BAR, or past it, has no address.
    #[test]
    fn the_capability_parses_and_locates_its_table() {
        let mut sim = device();
        let msix = MsiX::read(&mut sim, F).unwrap();
        assert_eq!(msix.offset, 0x70);
        assert_eq!(msix.table_size(), 8);
        assert_eq!((msix.table_bytes(), msix.pba_bytes()), (128, 8));
        assert!(!msix.is_enabled() && !msix.is_function_masked());
        assert_eq!(
            msix.table,
            MsixRegion {
                bir: 0,
                offset: 0x3000
            }
        );
        assert_eq!(msix.pba.offset, 0x3080);

        let bars = crate::hw::pci::scan(&mut sim).find(0, 6, 0).unwrap().bars;
        assert_eq!(
            msix.table.locate(&bars),
            Some(BusAddress::new(0x2_0001_3000))
        );
        assert_eq!(msix.pba.locate(&bars), Some(BusAddress::new(0x2_0001_3080)));
        let in_upper_half = MsixRegion { bir: 1, offset: 0 };
        assert_eq!(in_upper_half.locate(&bars), None);
        assert_eq!(MsixRegion { bir: 7, offset: 0 }.locate(&bars), None);
        assert_eq!(
            MsixRegion {
                bir: 0,
                offset: 0x1_0000
            }
            .locate(&bars),
            None
        );

        // 2048 entries is the most: 256 bytes of pending bits.
        set_capability(&mut sim, 0, 6, 0, 0x70, CAP_MSIX, 0x00, 0x07FF);
        let msix = MsiX::read(&mut sim, F).unwrap();
        assert_eq!((msix.table_size(), msix.pba_bytes()), (2048, 256));
    }

    /// Enable and function mask are read-modify-writes of message control, the table size and
    /// the header bytes kept.
    #[test]
    fn enable_and_function_mask_are_set_and_cleared() {
        let mut sim = device();
        let mut msix = MsiX::read(&mut sim, F).unwrap();
        msix.set_function_masked(&mut sim, true);
        msix.set_enabled(&mut sim, true);
        assert_eq!(sim.raw(0, 6, 0, 0x70), 0xC007_0011);
        assert!(msix.is_enabled() && msix.is_function_masked());
        msix.set_function_masked(&mut sim, false);
        assert_eq!(sim.raw(0, 6, 0, 0x70), 0x8007_0011);
        msix.set_enabled(&mut sim, false);
        assert_eq!(sim.raw(0, 6, 0, 0x70), 0x0007_0011);
    }

    /// An entry is masked before its address and data are written and stays masked until
    /// unmasked; the vector control's reserved bits are kept, and an index past the table is
    /// refused.
    #[test]
    fn table_entries_are_programmed_masked() {
        let mut sim = device();
        let msix = MsiX::read(&mut sim, F).unwrap();
        let mut table = Mapped::new(msix.table_bytes());
        table.dwords[2 * 4 + 3] = 0x8000_0000; // entry 2's vector control: a reserved bit
        let message = MsiMessage::local_apic(Destination::Physical(2), Delivery::Fixed, 0x51);
        msix.write_entry(&mut table, 2, message).unwrap();
        assert_eq!(
            table.writes,
            [
                (0x2C, 0x8000_0001),
                (0x20, 0xFEE0_2000),
                (0x24, 0),
                (0x28, 0x4051)
            ]
        );
        msix.set_entry_masked(&mut table, 2, false).unwrap();
        assert_eq!(table.dwords[2 * 4 + 3], 0x8000_0000);

        assert_eq!(
            msix.write_entry(&mut table, 8, message),
            Err(MsiError::Index)
        );
        assert_eq!(
            msix.set_entry_masked(&mut table, 8, true),
            Err(MsiError::Index)
        );

        let mut pba = Mapped::new(msix.pba_bytes());
        pba.dwords[0] = 1 << 5;
        assert_eq!(msix.is_pending(&mut pba, 5), Ok(true));
        assert_eq!(msix.is_pending(&mut pba, 4), Ok(false));
        assert_eq!(msix.is_pending(&mut pba, 9), Err(MsiError::Index));
    }
}
