//! Message signalled interrupts: the message a local APIC receives, and the MSI capability's
//! parsing and programming helpers.
//!
//! Windows 2000 had no MSI; the HAL uses it internally where a machine has no other route
//! (the xHCI controller on an ACPI machine without `_PRT`), shaped as later Windows HALs
//! program it, and a driver only ever sees IoConnectInterrupt's vector. These helpers write the
//! capability's registers; enabling MSI, and bus mastering (the message is a memory write the
//! function makes), are the owning driver's decisions, taken through its resources.
//!
//! The MSI capability (ID 0x05): message control at +2 (bit 0 enable, bits 3-1 the
//! multiple-message capable field, bits 6-4 the multiple-message enable field, bit 7 64-bit
//! address capable, bit 8 per-vector masking capable), the message address at +4, then the
//! upper address at +8 when 64-bit, then the 16-bit message data, then the mask and pending
//! bits when per-vector masking is there.

use super::caps::{find_capability, CAP_MSI};
use super::config::{ConfigIo, Function};

/// The local APIC's message address window: bits 31-20 are 0xFEE.
const APIC_MESSAGE_BASE: u64 = 0xFEE0_0000;
/// The address's redirection hint (bit 3) and destination mode (bit 2, 1 = logical).
const ADDRESS_REDIRECTION_HINT: u64 = 1 << 3;
const ADDRESS_LOGICAL: u64 = 1 << 2;
/// The data's delivery mode (bits 10-8) and level-assert bit (14); bit 15 = 0 is edge-triggered,
/// the only trigger mode a message has.
const DATA_LOWEST_PRIORITY: u32 = 1 << 8;
const DATA_ASSERT: u32 = 1 << 14;

const CONTROL_ENABLE: u16 = 1 << 0;
const CONTROL_MMC_SHIFT: u16 = 1;
const CONTROL_MME_SHIFT: u16 = 4;
const CONTROL_MME_MASK: u16 = 0x7 << CONTROL_MME_SHIFT;
const CONTROL_64BIT: u16 = 1 << 7;
const CONTROL_PER_VECTOR_MASKING: u16 = 1 << 8;

/// Where a message goes: one local APIC by its ID, or the set a logical destination names.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Destination {
    Physical(u8),
    Logical(u8),
}

/// How the destination's APICs take the message: the one named, or whichever of the set runs
/// at the lowest priority (the redirection hint set).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Delivery {
    Fixed,
    LowestPriority,
}

/// A message's address and data, as a function writes it to raise its interrupt: the same pair
/// goes in an MSI capability and an MSI-X table entry.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct MsiMessage {
    pub address: u64,
    pub data: u32,
}

impl MsiMessage {
    /// The message that delivers `vector` to an x86 local APIC destination, edge-triggered:
    /// address 0xFEE0_0000 with the destination ID in bits 19-12, data with the vector in bits
    /// 7-0 and the delivery mode in bits 10-8.
    pub const fn local_apic(destination: Destination, delivery: Delivery, vector: u8) -> Self {
        let (id, mode) = match destination {
            Destination::Physical(id) => (id, 0),
            Destination::Logical(id) => (id, ADDRESS_LOGICAL),
        };
        let (hint, delivery) = match delivery {
            Delivery::Fixed => (0, 0),
            Delivery::LowestPriority => (ADDRESS_REDIRECTION_HINT, DATA_LOWEST_PRIORITY),
        };
        MsiMessage {
            address: APIC_MESSAGE_BASE | (id as u64) << 12 | hint | mode,
            data: DATA_ASSERT | delivery | vector as u32,
        }
    }
}

/// Why a message could not be programmed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MsiError {
    /// The count is not a power of two the function can generate.
    Count,
    /// A multiple message varies the data's low bits: they must be zero.
    Misaligned,
    /// The address needs 64 bits and the function has 32.
    Address,
    /// The index is past the function's vectors (or table).
    Index,
}

/// A function's MSI capability, as it reads: where it sits and its message control.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Msi {
    pub function: Function,
    pub offset: u8,
    pub control: u16,
}

impl Msi {
    /// The function's MSI capability, if its capability list has one.
    pub fn read<C: ConfigIo>(cfg: &mut C, function: Function) -> Option<Msi> {
        let offset = find_capability(cfg, function, CAP_MSI)?;
        let control = (cfg.read_config(function.reg(offset)) >> 16) as u16;
        Some(Msi {
            function,
            offset,
            control,
        })
    }

    /// Whether the function takes a 64-bit message address.
    pub fn is_64bit(&self) -> bool {
        self.control & CONTROL_64BIT != 0
    }

    /// Whether each vector has a mask bit.
    pub fn per_vector_masking(&self) -> bool {
        self.control & CONTROL_PER_VECTOR_MASKING != 0
    }

    /// The vectors the function can generate: 1 to 32, a power of two (the reserved encodings
    /// read as 32).
    pub fn vectors_capable(&self) -> u8 {
        1 << ((self.control >> CONTROL_MMC_SHIFT) & 0x7).min(5)
    }

    /// The vectors enabled, as the multiple-message enable field reads.
    pub fn vectors_enabled(&self) -> u8 {
        1 << ((self.control & CONTROL_MME_MASK) >> CONTROL_MME_SHIFT).min(5)
    }

    pub fn is_enabled(&self) -> bool {
        self.control & CONTROL_ENABLE != 0
    }

    fn data_offset(&self) -> u8 {
        self.offset + if self.is_64bit() { 0x0C } else { 0x08 }
    }

    fn mask_offset(&self) -> u8 {
        self.data_offset() + 4
    }

    /// Program the message: the address, the data, and `count` vectors (the data's low
    /// `log2(count)` bits vary across them, so they must be zero). The enable bit is left as it
    /// is; the function should not be generating messages while this runs.
    pub fn program<C: ConfigIo>(
        &mut self,
        cfg: &mut C,
        message: MsiMessage,
        count: u8,
    ) -> Result<(), MsiError> {
        if !count.is_power_of_two() || count > self.vectors_capable() {
            return Err(MsiError::Count);
        }
        if message.data & (count as u32 - 1) != 0 {
            return Err(MsiError::Misaligned);
        }
        let upper = (message.address >> 32) as u32;
        if upper != 0 && !self.is_64bit() {
            return Err(MsiError::Address);
        }
        let f = self.function;
        cfg.write_config(f.reg(self.offset + 4), message.address as u32 & !0x3);
        if self.is_64bit() {
            cfg.write_config(f.reg(self.offset + 8), upper);
        }
        // The data register is 16 bits; the half beside it is reserved, written as zero.
        cfg.write_config(f.reg(self.data_offset()), message.data & 0xFFFF);
        let mme = (count.trailing_zeros() as u16) << CONTROL_MME_SHIFT;
        self.write_control(cfg, |control| control & !CONTROL_MME_MASK | mme);
        Ok(())
    }

    /// Set or clear the enable bit.
    pub fn set_enabled<C: ConfigIo>(&mut self, cfg: &mut C, enable: bool) {
        self.write_control(cfg, |control| {
            if enable {
                control | CONTROL_ENABLE
            } else {
                control & !CONTROL_ENABLE
            }
        });
    }

    /// Mask or unmask one vector; `Err(Index)` without per-vector masking or past the vectors
    /// the function can generate.
    pub fn set_masked<C: ConfigIo>(
        &self,
        cfg: &mut C,
        vector: u8,
        masked: bool,
    ) -> Result<(), MsiError> {
        if !self.per_vector_masking() || vector >= self.vectors_capable() {
            return Err(MsiError::Index);
        }
        let at = self.function.reg(self.mask_offset());
        let bits = cfg.read_config(at);
        let bit = 1u32 << vector;
        cfg.write_config(at, if masked { bits | bit } else { bits & !bit });
        Ok(())
    }

    /// The pending bits, with per-vector masking.
    pub fn pending<C: ConfigIo>(&self, cfg: &mut C) -> Option<u32> {
        self.per_vector_masking()
            .then(|| cfg.read_config(self.function.reg(self.mask_offset() + 4)))
    }

    /// Read-modify-write the message control register, refreshing the copy kept. The ID and
    /// next-pointer bytes beside it in the dword are read-only.
    fn write_control<C: ConfigIo>(&mut self, cfg: &mut C, change: impl FnOnce(u16) -> u16) {
        let at = self.function.reg(self.offset);
        let header = cfg.read_config(at);
        self.control = change((header >> 16) as u16);
        cfg.write_config(at, (self.control as u32) << 16 | header & 0xFFFF);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hw::pci::testkit::*;

    const F: Function = Function::new(0, 5, 0);

    /// A function with its MSI capability at 0x50, after a power-management one at 0x40.
    fn device(control: u16) -> SimConfig {
        let mut sim = SimConfig::new();
        program_device(&mut sim, 0, 5, 0, 0x8086, 0x10D3, 0x00, 0x020000, 0x00);
        set_capabilities(&mut sim, 0, 5, 0, 0x40);
        set_capability(&mut sim, 0, 5, 0, 0x40, 0x01, 0x50, 0x0003);
        set_capability(&mut sim, 0, 5, 0, 0x50, CAP_MSI, 0x00, control);
        sim
    }

    /// The x86 message: 0xFEE in the address's top bits, the destination ID in 19-12, the
    /// redirection hint and logical mode bits, and in the data the vector, the delivery mode and
    /// the assert bit, edge-triggered.
    #[test]
    fn local_apic_messages_encode_the_destination() {
        let fixed = MsiMessage::local_apic(Destination::Physical(3), Delivery::Fixed, 0x41);
        assert_eq!(fixed.address, 0xFEE0_3000);
        assert_eq!(fixed.data, 0x4041);
        let lowest =
            MsiMessage::local_apic(Destination::Logical(0x0F), Delivery::LowestPriority, 0xB2);
        assert_eq!(lowest.address, 0xFEE0_F00C);
        assert_eq!(lowest.data, 0x41B2);
        assert_eq!(lowest.data & 0x8000, 0, "edge-triggered");
    }

    /// The control register parses: 32- or 64-bit, per-vector masking, the vectors capable and
    /// enabled; a function without the capability has none.
    #[test]
    fn the_capability_parses() {
        // 64-bit, per-vector masking, 8 capable (MMC 3), 2 enabled (MME 1), enabled.
        let mut sim = device(0x0197);
        let msi = Msi::read(&mut sim, F).unwrap();
        assert_eq!(msi.offset, 0x50);
        assert!(msi.is_64bit() && msi.per_vector_masking() && msi.is_enabled());
        assert_eq!((msi.vectors_capable(), msi.vectors_enabled()), (8, 2));
        // 32-bit, single vector, no masking; reserved MMC 7 reads as 32.
        let msi = Msi::read(&mut device(0x0000), F).unwrap();
        assert!(!msi.is_64bit() && !msi.per_vector_masking() && !msi.is_enabled());
        assert_eq!(msi.vectors_capable(), 1);
        assert_eq!(
            Msi::read(&mut device(0x000E), F).unwrap().vectors_capable(),
            32
        );

        let mut plain = SimConfig::new();
        program_device(&mut plain, 0, 5, 0, 0x8086, 0x10D3, 0x00, 0x020000, 0x00);
        assert_eq!(Msi::read(&mut plain, F), None);
    }

    /// A 32-bit capability takes the address at +4 and the data at +8; the enable bit stays off
    /// and the ID and next bytes of the header dword are kept.
    #[test]
    fn a_32_bit_capability_is_programmed() {
        let mut sim = device(0x0004); // 4 capable
        let mut msi = Msi::read(&mut sim, F).unwrap();
        let message = MsiMessage::local_apic(Destination::Physical(1), Delivery::Fixed, 0x44);
        msi.program(&mut sim, message, 4).unwrap();
        assert_eq!(sim.raw(0, 5, 0, 0x54), 0xFEE0_1000);
        assert_eq!(sim.raw(0, 5, 0, 0x58), 0x4044);
        assert_eq!(
            sim.raw(0, 5, 0, 0x50),
            0x0024_0005,
            "MME 2 (four), not enabled"
        );
        assert_eq!(msi.vectors_enabled(), 4);
        assert!(!msi.is_enabled());

        msi.set_enabled(&mut sim, true);
        assert_eq!(sim.raw(0, 5, 0, 0x50), 0x0025_0005);
        msi.set_enabled(&mut sim, false);
        assert_eq!(sim.raw(0, 5, 0, 0x50), 0x0024_0005);

        // A 32-bit function cannot take a message above 4 GiB.
        let high = MsiMessage {
            address: 0x1_FEE0_0000,
            data: 0x40,
        };
        assert_eq!(msi.program(&mut sim, high, 1), Err(MsiError::Address));
        assert_eq!(msi.set_masked(&mut sim, 0, true), Err(MsiError::Index));
        assert_eq!(msi.pending(&mut sim), None);
    }

    /// A 64-bit capability with per-vector masking: the upper address at +8, the data at +0xC,
    /// the mask bits at +0x10 and the pending bits at +0x14.
    #[test]
    fn a_64_bit_capability_with_masking_is_programmed() {
        let mut sim = device(0x0186); // 64-bit, masking, 8 capable
        sim.set(0, 5, 0, 0x64, 0x0000_0002);
        let mut msi = Msi::read(&mut sim, F).unwrap();
        let message = MsiMessage {
            address: 0x1_0000_2000,
            data: 0x4050,
        };
        msi.program(&mut sim, message, 8).unwrap();
        assert_eq!(sim.raw(0, 5, 0, 0x54), 0x0000_2000);
        assert_eq!(sim.raw(0, 5, 0, 0x58), 0x1);
        assert_eq!(sim.raw(0, 5, 0, 0x5C), 0x4050);
        assert_eq!(msi.vectors_enabled(), 8);

        msi.set_masked(&mut sim, 3, true).unwrap();
        msi.set_masked(&mut sim, 7, true).unwrap();
        msi.set_masked(&mut sim, 3, false).unwrap();
        assert_eq!(sim.raw(0, 5, 0, 0x60), 0x80);
        assert_eq!(msi.set_masked(&mut sim, 8, true), Err(MsiError::Index));
        assert_eq!(msi.pending(&mut sim), Some(0x2));
    }

    /// The count must be a power of two the function can generate, and the vector block aligned
    /// to it.
    #[test]
    fn bad_counts_and_vectors_are_refused() {
        let mut sim = device(0x0004); // 4 capable
        let mut msi = Msi::read(&mut sim, F).unwrap();
        let at = |vector| MsiMessage::local_apic(Destination::Physical(0), Delivery::Fixed, vector);
        assert_eq!(msi.program(&mut sim, at(0x40), 3), Err(MsiError::Count));
        assert_eq!(msi.program(&mut sim, at(0x40), 8), Err(MsiError::Count));
        assert_eq!(msi.program(&mut sim, at(0x40), 0), Err(MsiError::Count));
        assert_eq!(
            msi.program(&mut sim, at(0x42), 4),
            Err(MsiError::Misaligned)
        );
        assert!(sim.writes.is_empty(), "a refused message writes nothing");
        assert_eq!(msi.program(&mut sim, at(0x42), 2), Ok(()));
    }
}
