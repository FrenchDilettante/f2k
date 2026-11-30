//! Base address registers: decoding and sizing each slot by the all-ones probe, with the
//! function's decoding off while the probe runs.

use core::fmt;

use super::config::{
    read_command,
    write_command,
    ConfigAddress,
    ConfigIo,
    Function,
    BAR,
    COMMAND_IO_SPACE,
    COMMAND_MEMORY_SPACE,
    HEADER_LAYOUT_MASK,
    INTERRUPT_LINE,
};
use crate::mem::phys::{PhysAddr, PhysWord};

// BAR encodings: bit 0 set = I/O space, memory type in bits 2-1 (2 = 64-bit), bit 3 =
// prefetchable; the address masks clear the low bits.
const BAR_IO: u32 = 0x1;
const BAR_TYPE_64BIT: u32 = 0x2;
const BAR_PREFETCHABLE: u32 = 0x8;
const IO_ADDRESS_MASK: u32 = 0xFFFF_FFFC;
const MEMORY_ADDRESS_MASK: u32 = 0xFFFF_FFF0;

/// A PCI-PCI bridge's bridge-control bit 3 (bit 19 of the dword at 0x3C): the bridge forwards
/// the legacy VGA ranges.
const BRIDGE_CONTROL_VGA: u32 = 1 << (16 + 3);

/// A memory BAR's address on the bus: 64 bits wide, as Windows' PHYSICAL_ADDRESS is, since
/// firmware may place a 64-bit BAR above 4 GiB. On x86 PCs the bus address is the CPU's physical
/// address; [`BusAddress::phys`] narrows it to what the memory manager can map today.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct BusAddress(u64);

impl BusAddress {
    pub const fn new(address: u64) -> Self {
        BusAddress(address)
    }

    /// The address's 64 bits.
    pub const fn get(self) -> u64 {
        self.0
    }

    /// Whether any byte of `size` bytes from here lies at or above 4 GiB.
    pub const fn reaches_above_4g(self, size: u64) -> bool {
        self.0.saturating_add(size) > 1 << 32
    }

    /// The physical address, if the memory manager's [`PhysWord`] holds it: `None` for a BAR
    /// above 4 GiB without PAE (slice P2 moves such a BAR below).
    pub fn phys(self) -> Option<PhysAddr> {
        PhysWord::try_from(self.0).ok().map(PhysAddr::new)
    }
}

impl fmt::Debug for BusAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "BusAddress({:#x})", self.0)
    }
}

/// One base address register, decoded and sized.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Bar {
    /// The slot is not implemented (sizing it reads back zero).
    None,
    /// An I/O BAR: the base address (bits 31-2).
    Io(u32),
    /// A memory BAR: the base address, the sized extent in bytes, whether it is
    /// prefetchable, and whether it is 64-bit (its upper half occupied the next slot).
    Memory {
        base: BusAddress,
        size: u64,
        prefetchable: bool,
        wide: bool,
    },
}

/// Whether the function's decoding may be turned off while its BARs are probed. Windows' PCI
/// driver keeps it on for the devices the machine cannot do without for that moment: host
/// bridges and the ISA, EISA and MCA bridges (the legacy ports, COM1 and the timers among them,
/// sit behind their subtractive decoding), VGA devices (the boot display draws through them), and
/// a PCI-PCI bridge forwarding the VGA ranges.
fn can_disable_decodes<C: ConfigIo>(
    cfg: &mut C,
    function: Function,
    class_code: u32,
    layout: u8,
) -> bool {
    let (class, subclass) = ((class_code >> 16) as u8, (class_code >> 8) as u8);
    match (class, subclass) {
        (0x06, 0x00..=0x03) => false,         // host, ISA, EISA and MCA bridges
        (0x03, 0x00) | (0x00, 0x01) => false, // VGA, and the pre-2.0 VGA class
        _ if layout == 1 => cfg.read_config(function.reg(INTERRUPT_LINE)) & BRIDGE_CONTROL_VGA == 0,
        _ => true,
    }
}

/// Size a function's BARs by the all-ones probe, restoring each slot's value after it. The
/// function's I/O and memory decoding is off while it runs, as Windows' PCI driver does, so a
/// BAR holding all ones never claims a bus cycle meant for another device; the command register
/// is restored after.
pub(super) fn read_bars<C: ConfigIo>(
    cfg: &mut C,
    function: Function,
    header_type: u8,
    class_code: u32,
) -> [Bar; 6] {
    // Only the type-0 layout carries six BARs; a bridge header has two, and past them sit
    // the bus-number registers, which the sizing probe must not touch.
    let layout = header_type & HEADER_LAYOUT_MASK;
    let bar_slots = match layout {
        0 => 6,
        1 => 2,
        _ => 0,
    };
    let mut bars = [Bar::None; 6];
    if bar_slots == 0 {
        return bars;
    }
    let command = read_command(cfg, function);
    let decodes = COMMAND_IO_SPACE | COMMAND_MEMORY_SPACE;
    let disable = command & decodes != 0 && can_disable_decodes(cfg, function, class_code, layout);
    if disable {
        write_command(cfg, function, command & !decodes);
    }
    let mut slot = 0;
    while slot < bar_slots {
        let at = function.reg(BAR + 4 * slot as u8);
        let (original, sized) = probe(cfg, at);
        // A 64-bit BAR in the last slot has no upper half to read: it decodes as 32-bit.
        let wide =
            sized & BAR_IO == 0 && (sized >> 1) & 0x3 == BAR_TYPE_64BIT && slot + 1 < bar_slots;
        let upper = if wide {
            Some(probe(cfg, function.reg(BAR + 4 * (slot + 1) as u8)))
        } else {
            None
        };
        bars[slot] = decode(original, sized, upper);
        slot += if wide { 2 } else { 1 };
    }
    if disable {
        write_command(cfg, function, command);
    }
    bars
}

/// One slot's value before the probe and its read-back after the all-ones write; the value is
/// restored.
fn probe<C: ConfigIo>(cfg: &mut C, at: ConfigAddress) -> (u32, u32) {
    let original = cfg.read_config(at);
    cfg.write_config(at, 0xFFFF_FFFF);
    let sized = cfg.read_config(at);
    cfg.write_config(at, original);
    (original, sized)
}

/// Decode one BAR from its value before the probe (`original`) and its read-back after the
/// all-ones write (`sized`); `upper` is a 64-bit memory BAR's upper half, probed the same way.
fn decode(original: u32, sized: u32, upper: Option<(u32, u32)>) -> Bar {
    if sized & BAR_IO != 0 {
        if sized & IO_ADDRESS_MASK == 0 {
            Bar::None
        } else {
            Bar::Io(original & IO_ADDRESS_MASK)
        }
    } else {
        let low = (sized & MEMORY_ADDRESS_MASK) as u64;
        let (upper_original, upper_sized) = upper.unwrap_or((0, 0));
        // A 32-bit BAR, and a 64-bit one whose upper half reads back zero (hardwired: it
        // decodes below 4 GiB only), size from the low dword alone.
        let upper_mask = match upper_sized {
            0 if low != 0 => 0xFFFF_FFFF,
            mask => mask as u64,
        };
        let mask = if upper.is_some() {
            upper_mask << 32 | low
        } else {
            0xFFFF_FFFF_0000_0000 | low
        };
        if low == 0 && upper_sized == 0 {
            return Bar::None;
        }
        Bar::Memory {
            base: BusAddress::new(
                (upper_original as u64) << 32 | (original & MEMORY_ADDRESS_MASK) as u64,
            ),
            size: (!mask).wrapping_add(1),
            prefetchable: sized & BAR_PREFETCHABLE != 0,
            wide: upper.is_some(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hw::pci::config::COMMAND_STATUS;
    use crate::hw::pci::scan;
    use crate::hw::pci::testkit::*;

    /// A type-0 device decodes in full: IDs, revision, the 24-bit class code, the header
    /// type, each BAR (sized by the all-ones probe, then restored), and the interrupt
    /// line/pin pair.
    #[test]
    fn a_device_decodes_in_full() {
        let mut sim = SimConfig::new();
        program_device(&mut sim, 0, 4, 0, 0x8086, 0x100E, 0x03, 0x020000, 0x00);
        // BAR0: 32-bit memory, 4 KiB at 0xE000_0000.
        set_bar(&mut sim, 0, 4, 0, 0, 0xE000_0000, 0xFFFF_F000);
        // BAR1: I/O, 16 bytes at 0xC000.
        set_bar(&mut sim, 0, 4, 0, 1, 0xC001, 0xFFFF_FFF1);
        // BAR2: unimplemented (no mask).
        // BAR3: prefetchable 32-bit memory, 8 KiB at 0xE100_0000.
        set_bar(&mut sim, 0, 4, 0, 3, 0xE100_0008, 0xFFFF_E008);
        set_interrupts(&mut sim, 0, 4, 0, 0x0B, 0x01);

        let devices = scan(&mut sim);
        assert_eq!(devices.len(), 1);
        let d = devices.find(0, 4, 0).unwrap();
        assert_eq!((d.bus, d.dev, d.func), (0, 4, 0));
        assert_eq!((d.vendor, d.device), (0x8086, 0x100E));
        assert_eq!(d.revision, 0x03);
        assert_eq!(d.class_code, 0x020000);
        assert_eq!(d.header_type, 0x00);
        assert_eq!(
            d.bars[0],
            Bar::Memory {
                base: BusAddress::new(0xE000_0000),
                size: 0x1000,
                prefetchable: false,
                wide: false
            }
        );
        assert_eq!(d.bars[1], Bar::Io(0xC000));
        assert_eq!(d.bars[2], Bar::None);
        assert_eq!(
            d.bars[3],
            Bar::Memory {
                base: BusAddress::new(0xE100_0000),
                size: 0x2000,
                prefetchable: true,
                wide: false
            }
        );
        assert_eq!(d.bars[4], Bar::None);
        assert_eq!(d.bars[5], Bar::None);
        assert_eq!(d.interrupt_pin, 0x01);
        assert_eq!(d.interrupt_line, 0x0B);

        // The sizing probe wrote all ones and restored every BAR to its programmed value.
        assert_eq!(sim.raw(0, 4, 0, BAR), 0xE000_0000);
        assert_eq!(sim.raw(0, 4, 0, BAR + 4), 0xC001);
        assert_eq!(
            sim.raw(0, 4, 0, BAR + 8),
            0,
            "BAR2 probed and restored to 0"
        );
        assert_eq!(sim.raw(0, 4, 0, BAR + 12), 0xE100_0008);
        assert!(sim
            .writes
            .iter()
            .any(|(a, v)| a.offset == BAR && *v == 0xFFFF_FFFF));
    }

    /// A 64-bit memory BAR (type bits 2-1 = 10) consumes two slots: the low dword carries the
    /// base and type, the next dword the upper half of the address and size. One whose upper
    /// half reads back zero (hardwired: it decodes below 4 GiB only) sizes from the low dword.
    #[test]
    fn a_64_bit_bar_consumes_two_slots() {
        let mut sim = SimConfig::new();
        program_device(&mut sim, 0, 8, 0, 0x10DE, 0x0A38, 0xA1, 0x030200, 0x00);
        // BAR0: 64-bit prefetchable memory, 512 MiB at 0xC000_0000; BAR1 is its upper half.
        set_bar(&mut sim, 0, 8, 0, 0, 0xC000_000C, 0xE000_000C);
        set_bar(&mut sim, 0, 8, 0, 1, 0, 0xFFFF_FFFF);
        // BAR2: an I/O BAR right after the wide one.
        set_bar(&mut sim, 0, 8, 0, 2, 0xD001, 0xFFFF_FFFD);
        // BAR3-4: 64-bit, 1 MiB, upper half hardwired to zero.
        set_bar(&mut sim, 0, 8, 0, 3, 0xFE00_0004, 0xFFF0_0004);
        set_bar(&mut sim, 0, 8, 0, 4, 0, 0);

        let devices = scan(&mut sim);
        let d = devices.find(0, 8, 0).unwrap();
        assert_eq!(
            d.bars[0],
            Bar::Memory {
                base: BusAddress::new(0xC000_0000),
                size: 0x2000_0000,
                prefetchable: true,
                wide: true
            }
        );
        assert_eq!(d.bars[1], Bar::None, "the upper half belongs to BAR0");
        assert_eq!(d.bars[2], Bar::Io(0xD000));
        assert_eq!(
            d.bars[3],
            Bar::Memory {
                base: BusAddress::new(0xFE00_0000),
                size: 0x10_0000,
                prefetchable: false,
                wide: true
            }
        );
        assert_eq!(d.bars[4], Bar::None);
        // Both halves were restored after sizing.
        assert_eq!(sim.raw(0, 8, 0, BAR), 0xC000_000C);
        assert_eq!(sim.raw(0, 8, 0, BAR + 4), 0);
    }

    /// Firmware may place a 64-bit BAR above 4 GiB, and size it past 4 GiB: the base keeps
    /// its upper half and the size its 64 bits; such a BAR has no physical address the memory
    /// manager can map without PAE.
    #[test]
    fn a_64_bit_bar_above_4_gib_keeps_its_upper_half() {
        let mut sim = SimConfig::new();
        program_device(&mut sim, 1, 0, 0, 0x10DE, 0x2684, 0xA1, 0x030000, 0x00);
        // BAR0-1: 16 GiB prefetchable at 0x40_0000_0000.
        set_bar(&mut sim, 1, 0, 0, 0, 0x0000_000C, 0x0000_000C);
        set_bar(&mut sim, 1, 0, 0, 1, 0x40, 0xFFFF_FFFC);
        // BAR2-3: 16 KiB at 0x1_2345_C000 (an xHCI's registers, say).
        set_bar(&mut sim, 1, 0, 0, 2, 0x2345_C004, 0xFFFF_C004);
        set_bar(&mut sim, 1, 0, 0, 3, 0x1, 0xFFFF_FFFF);
        let mut cfg = sim;
        let bars = read_bars(&mut cfg, Function::new(1, 0, 0), 0x00, 0x0C0330);

        let Bar::Memory {
            base, size, wide, ..
        } = bars[0]
        else {
            panic!("BAR0 is memory")
        };
        assert_eq!(
            (base.get(), size, wide),
            (0x40_0000_0000, 0x4_0000_0000, true)
        );
        assert!(base.reaches_above_4g(size));
        assert_eq!(
            base.phys(),
            None,
            "no PAE yet: P2 moves such a BAR below 4 GiB"
        );

        let Bar::Memory { base, size, .. } = bars[2] else {
            panic!("BAR2 is memory")
        };
        assert_eq!((base.get(), size), (0x1_2345_C000, 0x4000));
        assert_eq!(bars[1], Bar::None);
        assert_eq!(bars[3], Bar::None);
        assert_eq!(
            cfg.raw(1, 0, 0, BAR + 12),
            0x1,
            "the upper half is restored"
        );

        let low = BusAddress::new(0xFEB0_0000);
        assert!(!low.reaches_above_4g(0x1000));
        assert!(BusAddress::new(0xFFFF_F000).reaches_above_4g(0x2000));
        assert_eq!(low.phys(), Some(PhysAddr::new(0xFEB0_0000)));
    }

    /// The reserved memory type (bits 2-1 = 11) is no 64-bit BAR, and a 64-bit type in the last
    /// slot has no upper half to read: both decode as 32-bit and take one slot, and the probe
    /// never reaches past the BARs (0x28 is the CardBus CIS pointer).
    #[test]
    fn only_type_10_in_a_slot_with_a_successor_is_64_bit() {
        let mut sim = SimConfig::new();
        program_device(&mut sim, 0, 3, 0, 0x1234, 0x0001, 0x00, 0x020000, 0x00);
        set_bar(&mut sim, 0, 3, 0, 0, 0xE000_0006, 0xFFFF_F006);
        set_bar(&mut sim, 0, 3, 0, 1, 0xE000_1000, 0xFFFF_F000);
        set_bar(&mut sim, 0, 3, 0, 5, 0xE000_2004, 0xFFFF_F004);
        let bars = read_bars(&mut sim, Function::new(0, 3, 0), 0x00, 0x020000);
        let memory = |base, wide| Bar::Memory {
            base: BusAddress::new(base),
            size: 0x1000,
            prefetchable: false,
            wide,
        };
        assert_eq!(bars[0], memory(0xE000_0000, false));
        assert_eq!(bars[1], memory(0xE000_1000, false));
        assert_eq!(bars[5], memory(0xE000_2000, false));
        assert!(sim.writes.iter().all(|(a, _)| a.offset < 0x28));
    }

    /// While the BARs hold all ones the function decodes nothing: the command register's I/O
    /// and memory bits go off before the first probe and come back after the last, the other
    /// command bits kept, and the write-one-to-clear status bits untouched. A function that
    /// decodes nothing gets no command write at all.
    #[test]
    fn decoding_is_off_while_the_bars_are_probed() {
        let mut sim = SimConfig::new();
        program_device(&mut sim, 0, 4, 0, 0x8086, 0x100E, 0x03, 0x020000, 0x00);
        set_bar(&mut sim, 0, 4, 0, 0, 0xE000_0000, 0xFFFF_F000);
        set_bar(&mut sim, 0, 4, 0, 1, 0xC001, 0xFFFF_FFF1);
        // Bus master, memory and I/O on; status: a master abort and the capability list.
        sim.set(0, 4, 0, COMMAND_STATUS, 0x2010_0007);
        read_bars(&mut sim, Function::new(0, 4, 0), 0x00, 0x020000);

        let command: std::vec::Vec<_> = sim
            .writes
            .iter()
            .enumerate()
            .filter(|(_, (a, _))| a.offset == COMMAND_STATUS)
            .map(|(i, (_, v))| (i, *v))
            .collect();
        let probes: std::vec::Vec<_> = sim
            .writes
            .iter()
            .enumerate()
            .filter(|(_, (a, _))| (BAR..0x28).contains(&a.offset))
            .map(|(i, _)| i)
            .collect();
        assert_eq!(command.len(), 2);
        assert_eq!(
            command[0].1, 0x0004,
            "decoding off, bus mastering kept, status zeros"
        );
        assert_eq!(command[1].1, 0x0007, "the command register restored");
        assert!(command[0].0 < probes[0] && *probes.last().unwrap() < command[1].0);
        assert_eq!(
            sim.raw(0, 4, 0, COMMAND_STATUS),
            0x2010_0007,
            "status untouched"
        );

        let mut idle = SimConfig::new();
        program_device(&mut idle, 0, 4, 0, 0x8086, 0x100E, 0x03, 0x020000, 0x00);
        idle.set(0, 4, 0, COMMAND_STATUS, 0x0000_0004);
        read_bars(&mut idle, Function::new(0, 4, 0), 0x00, 0x020000);
        assert!(idle.writes.iter().all(|(a, _)| a.offset != COMMAND_STATUS));
    }

    /// The devices the machine cannot lose for the probe's moment keep decoding: host, ISA,
    /// EISA and MCA bridges, VGA (and pre-2.0 VGA) devices, and a PCI-PCI bridge forwarding the
    /// VGA ranges. Another bridge has its decoding turned off like any device.
    #[test]
    fn critical_devices_keep_decoding() {
        for (class_code, header_type, bridge_control) in [
            (0x060000, 0x00, 0),
            (0x060100, 0x00, 0),
            (0x060200, 0x00, 0),
            (0x060300, 0x00, 0),
            (0x030000, 0x00, 0),
            (0x000100, 0x00, 0),
            (0x060400, 0x01, 0x0008),
        ] {
            let mut sim = SimConfig::new();
            program_device(
                &mut sim,
                0,
                1,
                0,
                0x8086,
                0x1234,
                0,
                class_code,
                header_type,
            );
            sim.set(0, 1, 0, COMMAND_STATUS, 0x0003);
            sim.set(0, 1, 0, INTERRUPT_LINE, bridge_control << 16);
            set_bar(&mut sim, 0, 1, 0, 0, 0xE000_0000, 0xFFFF_F000);
            let bars = read_bars(&mut sim, Function::new(0, 1, 0), header_type, class_code);
            assert!(matches!(bars[0], Bar::Memory { .. }));
            assert!(
                sim.writes.iter().all(|(a, _)| a.offset != COMMAND_STATUS),
                "class {class_code:06x} keeps decoding"
            );
        }

        let mut sim = SimConfig::new();
        program_device(&mut sim, 0, 1, 0, 0x8086, 0x1234, 0, 0x060400, 0x01);
        sim.set(0, 1, 0, COMMAND_STATUS, 0x0003);
        read_bars(&mut sim, Function::new(0, 1, 0), 0x01, 0x060400);
        assert_eq!(
            sim.writes
                .iter()
                .filter(|(a, _)| a.offset == COMMAND_STATUS)
                .count(),
            2
        );
    }
}
