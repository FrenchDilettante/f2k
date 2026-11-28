//! Base address registers: decoding and sizing each slot by the all-ones probe.

use super::config::{ConfigAddress, ConfigIo, BAR, HEADER_LAYOUT_MASK};

// BAR encodings: bit 0 set = I/O space, memory type in bits 2-1 (3 = 64-bit), bit 3 =
// prefetchable; the address masks clear the low bits.
const BAR_IO: u32 = 0x1;
const BAR_TYPE_64BIT: u32 = 0x3;
const BAR_PREFETCHABLE: u32 = 0x8;
const IO_ADDRESS_MASK: u32 = 0xFFFF_FFFC;
const MEMORY_ADDRESS_MASK: u32 = 0xFFFF_FFF0;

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
        base: u32,
        size: u32,
        prefetchable: bool,
        wide: bool,
    },
}

/// Size a function's BARs by the all-ones probe, restoring each slot's value after it.
pub(super) fn read_bars<C: ConfigIo>(
    cfg: &mut C,
    bus: u8,
    dev: u8,
    func: u8,
    header_type: u8,
) -> [Bar; 6] {
    let addr = |offset: u8| ConfigAddress::new(bus, dev, func, offset);
    // Only the type-0 layout carries six BARs; a bridge header has two, and past them sit
    // the bus-number registers, which the sizing probe must not touch.
    let bar_slots = match header_type & HEADER_LAYOUT_MASK {
        0 => 6,
        1 => 2,
        _ => 0,
    };
    let mut bars = [Bar::None; 6];
    let mut slot = 0;
    while slot < bar_slots {
        let offset = BAR + 4 * slot as u8;
        let original = cfg.read_config(addr(offset));
        cfg.write_config(addr(offset), 0xFFFF_FFFF);
        let sized = cfg.read_config(addr(offset));
        cfg.write_config(addr(offset), original);
        let (bar, used) = size_bar(cfg, addr(offset), original, sized);
        bars[slot] = bar;
        slot += used;
    }
    bars
}

/// Decode one BAR from its value before the probe (`original`) and its read-back after the
/// all-ones write (`sized`). Returns the BAR and how many slots it consumed: two for a
/// 64-bit memory BAR, whose upper half sits in the next slot.
fn size_bar<C: ConfigIo>(
    cfg: &mut C,
    addr: ConfigAddress,
    original: u32,
    sized: u32,
) -> (Bar, usize) {
    if sized & BAR_IO != 0 {
        let mask = sized & IO_ADDRESS_MASK;
        let size = (!mask).wrapping_add(1);
        if size == 0 {
            (Bar::None, 1)
        } else {
            (Bar::Io(original & IO_ADDRESS_MASK), 1)
        }
    } else {
        // Memory BAR: type in bits 2-1 (3 = 64-bit), bit 3 prefetchable.
        let wide = (sized >> 1) & 0x3 == BAR_TYPE_64BIT;
        let prefetchable = sized & BAR_PREFETCHABLE != 0;
        let low = (sized & MEMORY_ADDRESS_MASK) as u64;
        let mask = if wide {
            let upper = ConfigAddress {
                offset: addr.offset + 4,
                ..addr
            };
            let upper_original = cfg.read_config(upper);
            cfg.write_config(upper, 0xFFFF_FFFF);
            let upper_sized = cfg.read_config(upper);
            cfg.write_config(upper, upper_original);
            low | (upper_sized as u64) << 32
        } else {
            low
        };
        let size = (!mask).wrapping_add(1);
        let used = if wide { 2 } else { 1 };
        if size == 0 {
            (Bar::None, used)
        } else {
            // The size field is 32 bits: an extent of 4 GiB or more keeps its low 32 bits.
            (
                Bar::Memory {
                    base: original & MEMORY_ADDRESS_MASK,
                    size: size as u32,
                    prefetchable,
                    wide,
                },
                used,
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
                base: 0xE000_0000,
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
                base: 0xE100_0000,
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

    /// A 64-bit memory BAR (type bits 11) consumes two slots: the low dword carries the base
    /// and type, the next dword the upper half of the address and size.
    #[test]
    fn a_64_bit_bar_consumes_two_slots() {
        let mut sim = SimConfig::new();
        program_device(&mut sim, 0, 8, 0, 0x10DE, 0x0A38, 0xA1, 0x030000, 0x00);
        // BAR0: 64-bit prefetchable memory, 512 MiB at 0xC000_0000; BAR1 is its upper half.
        set_bar(&mut sim, 0, 8, 0, 0, 0xC000_000E, 0xE000_000E);
        set_bar(&mut sim, 0, 8, 0, 1, 0, 0x0000_0000);
        // BAR2: an I/O BAR right after the wide one.
        set_bar(&mut sim, 0, 8, 0, 2, 0xD001, 0xFFFF_FFFD);

        let devices = scan(&mut sim);
        let d = devices.find(0, 8, 0).unwrap();
        assert_eq!(
            d.bars[0],
            Bar::Memory {
                base: 0xC000_0000,
                size: 0x2000_0000,
                prefetchable: true,
                wide: true
            }
        );
        assert_eq!(d.bars[1], Bar::None, "the upper half belongs to BAR0");
        assert_eq!(d.bars[2], Bar::Io(0xD000));
        // Both halves were restored after sizing.
        assert_eq!(sim.raw(0, 8, 0, BAR), 0xC000_000E);
        assert_eq!(sim.raw(0, 8, 0, BAR + 4), 0);
    }
}
