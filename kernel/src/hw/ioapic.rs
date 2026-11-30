//! The I/O APIC: the multiprocessor HALs' (halmps, halmacpi) device interrupt controller, the
//! other half of the APIC pair beside each processor's local APIC ([`super::lapic`]).
//!
//! Each I/O APIC serves a run of global system interrupts (GSIs) from the MADT's base, one input
//! pin each, and turns a pin's signal into a message to the local APICs its redirection entry
//! names: the vector, the delivery mode, the destination, the pin's trigger and polarity, and a
//! mask. The registers sit behind an index/data pair at the MADT's address: IOREGSEL (offset 0)
//! selects a register, IOWIN (offset 0x10) reads or writes it.
//!
//! **One access is two.** A register access is the select then the window, and an access
//! elsewhere between them (another processor's, or on this one an interrupt's or a preempting
//! thread's: HalEnableSystemInterrupt comes at any level) would read or write the other's
//! register. Each chip's pair is therefore held under its own spin lock, taken with interrupts
//! masked (the x86 form of halmps's own I/O APIC lock, HalpAcquireHighLevelLock: `cli`, then the
//! lock): a leaf lock, held over a few register accesses, reached at every level. A redirection
//! entry's two halves are written under one hold, in the order that never lets a half-written
//! entry deliver: the destination before the unmasking low word, the masking low word before
//! anything else.
//!
//! **ISA interrupts and the MADT's overrides.** An ISA interrupt arrives on the GSI of its own
//! number, edge-triggered and active high, unless an interrupt source override says otherwise
//! (QEMU's IRQ 0 on GSI 2; its PCI-routed 5, 9, 10, 11 level-triggered). [`isa_line`] applies the
//! table as halmacpi does: the override's GSI, its polarity and trigger where it gives them, ISA's
//! conforming modes where it says "as the bus"; and an ISA number whose own GSI another source's
//! override took has no line of its own.

// The drivers' readers are the slices after this one (the APIC personality, the timers); until they
// land, the target build reaches them only from the apic-smoke report.
#![cfg_attr(not(test), allow(dead_code, unused_imports))]

use super::lapic::{DeliveryMode, Polarity, Trigger};
use crate::hal::acpi::madt::{self, Madt};
use crate::sync::spin::SpinLock;

/// The ID register.
const REGISTER_ID: u8 = 0x00;
/// The version register.
const REGISTER_VERSION: u8 = 0x01;
/// The arbitration ID register.
const REGISTER_ARBITRATION: u8 = 0x02;
/// The first redirection entry's low word; entry `n` is the pair from `0x10 + 2n`.
const REGISTER_REDIRECTION: u8 = 0x10;

/// IOREGSEL's offset from the chip's base.
pub const SELECT_OFFSET: u32 = 0x00;
/// IOWIN's offset from the chip's base.
pub const WINDOW_OFFSET: u32 = 0x10;
/// The register window's length: IOREGSEL to the end of IOWIN.
pub const WINDOW_LEN: u32 = 0x20;

// Redirection entry fields (the low word's; the destination is the high word's top byte).
const ENTRY_VECTOR: u64 = 0xFF;
const ENTRY_DELIVERY_SHIFT: u32 = 8;
const ENTRY_LOGICAL: u64 = 1 << 11;
const ENTRY_PENDING: u64 = 1 << 12;
const ENTRY_ACTIVE_LOW: u64 = 1 << 13;
const ENTRY_REMOTE_IRR: u64 = 1 << 14;
const ENTRY_LEVEL: u64 = 1 << 15;
const ENTRY_MASKED: u64 = 1 << 16;
const ENTRY_DESTINATION_SHIFT: u32 = 56;

/// An I/O APIC's register pair: each call is one access to IOREGSEL or IOWIN. The driver holds its
/// lock over each select-and-window sequence.
pub trait Window {
    fn select(&self, register: u8);
    fn read(&self) -> u32;
    fn write(&self, value: u32);
}

/// The version register.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Version {
    /// 0x11 for an 82093AA, 0x20 for the later ones (and QEMU's), which add the EOI register.
    pub version: u8,
    /// The highest redirection entry's index: the pins served, less one (23 on a PC's first I/O
    /// APIC).
    pub max_redirection_entry: u8,
}

impl Version {
    pub fn decode(value: u32) -> Self {
        Self {
            version: value as u8,
            max_redirection_entry: (value >> 16) as u8,
        }
    }

    /// How many pins the chip serves.
    pub fn pins(&self) -> u32 {
        u32::from(self.max_redirection_entry) + 1
    }
}

/// How a redirection entry's destination is read.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum DestinationMode {
    /// The destination is one local APIC's ID.
    #[default]
    Physical,
    /// The destination is a set of local APICs, matched against their logical destination
    /// registers (halmps's flat model: one bit a processor, lowest-priority delivery among them).
    Logical,
}

/// One redirection entry, decoded.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct RedirectionEntry {
    pub vector: u8,
    pub delivery: DeliveryMode,
    pub destination_mode: DestinationMode,
    /// Delivery status (read only): sent and not yet accepted.
    pub pending: bool,
    pub polarity: Polarity,
    /// Remote IRR (read only): a level-triggered interrupt accepted and not yet ended.
    pub remote_irr: bool,
    pub trigger: Trigger,
    pub masked: bool,
    /// A local APIC ID (physical) or a set of them (logical): the high word's top byte.
    pub destination: u8,
}

impl RedirectionEntry {
    /// A masked entry: what reset leaves in each.
    pub const MASKED: Self = Self {
        vector: 0,
        delivery: DeliveryMode::Fixed,
        destination_mode: DestinationMode::Physical,
        pending: false,
        polarity: Polarity::High,
        remote_irr: false,
        trigger: Trigger::Edge,
        masked: true,
        destination: 0,
    };

    pub fn decode(value: u64) -> Self {
        Self {
            vector: value as u8,
            delivery: DeliveryMode::decode((value >> ENTRY_DELIVERY_SHIFT) as u32),
            destination_mode: if value & ENTRY_LOGICAL != 0 {
                DestinationMode::Logical
            } else {
                DestinationMode::Physical
            },
            pending: value & ENTRY_PENDING != 0,
            polarity: if value & ENTRY_ACTIVE_LOW != 0 {
                Polarity::Low
            } else {
                Polarity::High
            },
            remote_irr: value & ENTRY_REMOTE_IRR != 0,
            trigger: if value & ENTRY_LEVEL != 0 {
                Trigger::Level
            } else {
                Trigger::Edge
            },
            masked: value & ENTRY_MASKED != 0,
            destination: (value >> ENTRY_DESTINATION_SHIFT) as u8,
        }
    }

    /// The entry as written: the read-only bits never set.
    pub fn encode(&self) -> u64 {
        let mut value = u64::from(self.vector) & ENTRY_VECTOR;
        value |= u64::from(self.delivery.encode()) << ENTRY_DELIVERY_SHIFT;
        if self.destination_mode == DestinationMode::Logical {
            value |= ENTRY_LOGICAL;
        }
        if self.polarity == Polarity::Low {
            value |= ENTRY_ACTIVE_LOW;
        }
        if self.trigger == Trigger::Level {
            value |= ENTRY_LEVEL;
        }
        if self.masked {
            value |= ENTRY_MASKED;
        }
        value | u64::from(self.destination) << ENTRY_DESTINATION_SHIFT
    }
}

/// One I/O APIC: its register pair, its lock, and the GSIs it serves.
pub struct IoApic<W: Window> {
    window: W,
    /// Held over every select-and-window sequence (the module notes).
    lock: SpinLock,
    gsi_base: u32,
    pins: u32,
}

impl<W: Window> IoApic<W> {
    /// The chip behind `window`, serving GSIs from `gsi_base` (the MADT's): its version register
    /// read for the number of pins.
    pub fn new(window: W, gsi_base: u32) -> Self {
        let mut chip = Self {
            window,
            lock: SpinLock::new(),
            gsi_base,
            pins: 0,
        };
        chip.pins = chip.version().pins();
        chip
    }

    /// One register's value.
    fn read(&self, register: u8) -> u32 {
        let _lock = self.lock.acquire_masked();
        self.window.select(register);
        self.window.read()
    }

    /// The ID the chip answers to on the APIC bus: bits 24-27 (the 82093AA's four; later chips'
    /// bits 28-31 are reserved, and a system-bus delivery has no use for them).
    pub fn id(&self) -> u8 {
        (self.read(REGISTER_ID) >> 24) as u8 & 0x0F
    }

    pub fn version(&self) -> Version {
        Version::decode(self.read(REGISTER_VERSION))
    }

    /// The arbitration ID (bits 24-27).
    pub fn arbitration_id(&self) -> u8 {
        (self.read(REGISTER_ARBITRATION) >> 24) as u8 & 0x0F
    }

    /// The first GSI the chip serves.
    pub fn gsi_base(&self) -> u32 {
        self.gsi_base
    }

    /// How many pins the chip serves (the version register's, read when the driver was made).
    pub fn pins(&self) -> u32 {
        self.pins
    }

    /// The pin that carries `gsi`, when this chip serves it.
    pub fn pin(&self, gsi: u32) -> Option<u8> {
        gsi.checked_sub(self.gsi_base)
            .filter(|&pin| pin < self.pins)
            .map(|pin| pin as u8)
    }

    /// The low word's register for `pin`.
    fn entry_register(&self, pin: u8) -> u8 {
        assert!(
            u32::from(pin) < self.pins,
            "pin {pin} past the chip's {} pins",
            self.pins
        );
        REGISTER_REDIRECTION + 2 * pin
    }

    /// Pin `pin`'s redirection entry: both words read under one hold.
    pub fn redirection(&self, pin: u8) -> RedirectionEntry {
        let low = self.entry_register(pin);
        let _lock = self.lock.acquire_masked();
        self.window.select(low);
        let low_word = self.window.read();
        self.window.select(low + 1);
        let high_word = self.window.read();
        RedirectionEntry::decode(u64::from(high_word) << 32 | u64::from(low_word))
    }

    /// Write pin `pin`'s redirection entry, both words under one hold. An entry that unmasks is
    /// written destination first, so the low word's write (the one that opens the pin) finds its
    /// destination in place; one that masks is written low word first, so the pin is shut before
    /// its destination changes.
    pub fn set_redirection(&self, pin: u8, entry: RedirectionEntry) {
        let low = self.entry_register(pin);
        let value = entry.encode();
        let (low_word, high_word) = (value as u32, (value >> 32) as u32);
        let _lock = self.lock.acquire_masked();
        if entry.masked {
            self.window.select(low);
            self.window.write(low_word);
            self.window.select(low + 1);
            self.window.write(high_word);
        } else {
            self.window.select(low + 1);
            self.window.write(high_word);
            self.window.select(low);
            self.window.write(low_word);
        }
    }

    /// Set or clear pin `pin`'s mask, keeping the rest of its entry: one read and one write of the
    /// low word under one hold (HalEnableSystemInterrupt and HalDisableSystemInterrupt's step).
    pub fn set_masked(&self, pin: u8, masked: bool) {
        let low = self.entry_register(pin);
        let _lock = self.lock.acquire_masked();
        self.window.select(low);
        let word = u64::from(self.window.read());
        let word = if masked {
            word | ENTRY_MASKED
        } else {
            word & !ENTRY_MASKED
        };
        self.window.write(word as u32);
    }

    /// Mask every pin (the personality's start: nothing delivers until a driver connects it).
    pub fn mask_all(&self) {
        for pin in 0..self.pins {
            self.set_masked(pin as u8, true);
        }
    }
}

/// An ISA interrupt's line through the I/O APICs, after the MADT's overrides.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct IsaLine {
    pub gsi: u32,
    pub polarity: Polarity,
    pub trigger: Trigger,
}

/// ISA's conforming polarity and trigger: active high, edge-triggered. The MPS INTI flags' reserved
/// encodings are read as conforming too (halmacpi's reading: a firmware's typo, not a request).
fn isa_modes(polarity: madt::Polarity, trigger: madt::Trigger) -> (Polarity, Trigger) {
    let polarity = match polarity {
        madt::Polarity::Low => Polarity::Low,
        madt::Polarity::High | madt::Polarity::Bus | madt::Polarity::Reserved => Polarity::High,
    };
    let trigger = match trigger {
        madt::Trigger::Level => Trigger::Level,
        madt::Trigger::Edge | madt::Trigger::Bus | madt::Trigger::Reserved => Trigger::Edge,
    };
    (polarity, trigger)
}

/// Where ISA interrupt `irq` arrives and how its pin is driven: an override's GSI and modes, or
/// its own number's GSI at ISA's conforming modes. None when it has no override and another
/// source's override took its own number's GSI (QEMU's IRQ 2: GSI 2 is IRQ 0's).
pub fn isa_line(madt: &Madt, irq: u8) -> Option<IsaLine> {
    let own = madt.overrides.iter().any(|o| o.bus == 0 && o.source == irq);
    let taken = madt
        .overrides
        .iter()
        .any(|o| o.bus == 0 && o.source != irq && o.gsi == u32::from(irq));
    if !own && taken {
        return None;
    }
    let route = madt.isa_route(irq);
    let (polarity, trigger) = isa_modes(route.polarity, route.trigger);
    Some(IsaLine {
        gsi: route.gsi,
        polarity,
        trigger,
    })
}

impl IsaLine {
    /// The line's redirection entry: fixed delivery of `vector` to the local APIC `destination`
    /// (physical mode), at the line's polarity and trigger, masked until a driver connects it.
    pub fn entry(&self, vector: u8, destination: u8) -> RedirectionEntry {
        RedirectionEntry {
            vector,
            polarity: self.polarity,
            trigger: self.trigger,
            destination,
            ..RedirectionEntry::MASKED
        }
    }
}

#[cfg(target_arch = "x86")]
pub use target::{open, Mmio};

/// On target: the register pair through the MMIO region.
#[cfg(target_arch = "x86")]
mod target {
    use super::{IoApic, Window, SELECT_OFFSET, WINDOW_LEN, WINDOW_OFFSET};
    use crate::hal::acpi::madt;
    use crate::mem::dma;

    /// The register pair at this virtual address, mapped uncached for the kernel's lifetime. Only
    /// [`open`] makes one, and nothing unmaps it.
    pub struct Mmio {
        base: u32,
    }

    impl Window for Mmio {
        fn select(&self, register: u8) {
            let at = (self.base + SELECT_OFFSET) as usize as *mut u32;
            // SAFETY: `base` maps the chip's register window, uncached, for the kernel's lifetime
            // (`open` made it and nothing unmaps it); IOREGSEL is the aligned word at its start.
            // The write reaches the device, never memory Rust owns.
            unsafe { core::ptr::write_volatile(at, u32::from(register)) }
        }

        fn read(&self) -> u32 {
            let at = (self.base + WINDOW_OFFSET) as usize as *const u32;
            // SAFETY: as in `select`; IOWIN is the aligned word at offset 0x10, inside the mapping.
            unsafe { core::ptr::read_volatile(at) }
        }

        fn write(&self, value: u32) {
            let at = (self.base + WINDOW_OFFSET) as usize as *mut u32;
            // SAFETY: as in `read`.
            unsafe { core::ptr::write_volatile(at, value) }
        }
    }

    /// The I/O APIC the MADT names, its registers mapped uncached into the MMIO region for good;
    /// none when the region is full.
    pub fn open(entry: &madt::IoApic) -> Option<IoApic<Mmio>> {
        let base = dma::map_io_space(u64::from(entry.address), WINDOW_LEN, false)?;
        Some(IoApic::new(Mmio { base }, entry.gsi_base))
    }
}

/// The I/O APICs on COM1 (the apic-smoke boot): each one's ID, version and pins, and IRQ 0's line
/// after the overrides, read without changing anything.
#[cfg(all(target_arch = "x86", feature = "apic-smoke"))]
pub fn smoke(madt: &Madt) {
    for entry in madt.io_apics.iter() {
        let Some(chip) = open(entry) else {
            crate::klog!(
                Debug,
                "apic",
                "apic-smoke: io apic at {:#x} unmappable",
                entry.address
            );
            continue;
        };
        let version = chip.version();
        crate::klog!(
            Debug,
            "apic",
            "apic-smoke: io apic id {} version {:#x}, {} pins from gsi {}",
            chip.id(),
            version.version,
            version.pins(),
            chip.gsi_base()
        );
    }
    if let Some(line) = isa_line(madt, 0) {
        crate::klog!(
            Debug,
            "apic",
            "apic-smoke: isa irq 0 -> gsi {}, {:?}, {:?}",
            line.gsi,
            line.polarity,
            line.trigger
        );
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::Mutex;
    use std::vec::Vec;

    use super::*;
    use crate::hal::acpi::sdt::Table;

    /// A simulated I/O APIC: IOREGSEL and the registers it selects, with the chip's rules (the
    /// version and the entries' status bits read only, the ID's four bits), and every access in
    /// order. Shared between threads like the real chip, each access yielding the processor so
    /// that a select and its window access come apart if nothing holds them together.
    struct Sim {
        select: AtomicU32,
        registers: [AtomicU32; 0x40],
        accesses: Mutex<Vec<Access>>,
    }

    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    enum Access {
        Select(u8),
        Read(u32),
        Write(u32),
    }

    /// The entries' read-only bits: delivery status and remote IRR.
    const READ_ONLY: u32 = (ENTRY_PENDING | ENTRY_REMOTE_IRR) as u32;

    impl Sim {
        /// QEMU's chip: ID 0, version 0x20, 24 pins, every entry masked.
        fn new() -> Self {
            let sim = Self {
                select: AtomicU32::new(0),
                registers: core::array::from_fn(|_| AtomicU32::new(0)),
                accesses: Mutex::new(Vec::new()),
            };
            sim.set(REGISTER_VERSION, 0x0017_0020);
            for pin in 0..24 {
                sim.set(REGISTER_REDIRECTION + 2 * pin, ENTRY_MASKED as u32);
            }
            sim
        }

        fn get(&self, register: u8) -> u32 {
            self.registers[usize::from(register)].load(Ordering::SeqCst)
        }

        fn set(&self, register: u8, value: u32) {
            self.registers[usize::from(register)].store(value, Ordering::SeqCst);
        }

        fn log(&self, access: Access) {
            self.accesses.lock().unwrap().push(access);
            std::thread::yield_now();
        }

        fn take_log(&self) -> Vec<Access> {
            core::mem::take(&mut *self.accesses.lock().unwrap())
        }
    }

    impl Window for &Sim {
        fn select(&self, register: u8) {
            self.log(Access::Select(register));
            self.select.store(u32::from(register), Ordering::SeqCst);
        }

        fn read(&self) -> u32 {
            let value = self.get(self.select.load(Ordering::SeqCst) as u8);
            self.log(Access::Read(value));
            value
        }

        fn write(&self, value: u32) {
            self.log(Access::Write(value));
            let register = self.select.load(Ordering::SeqCst) as u8;
            match register {
                REGISTER_ID | REGISTER_ARBITRATION => self.set(register, value & 0x0F00_0000),
                REGISTER_VERSION => {}
                r if r >= REGISTER_REDIRECTION && (r - REGISTER_REDIRECTION) % 2 == 0 => {
                    let kept = self.get(r) & READ_ONLY;
                    self.set(r, value & !READ_ONLY | kept);
                }
                r => self.set(r, value),
            }
        }
    }

    fn chip(sim: &Sim) -> IoApic<&Sim> {
        let chip = IoApic::new(sim, 0);
        sim.take_log();
        chip
    }

    /// The version register gives the pins (the highest entry's index plus one); the ID and the
    /// arbitration ID are bits 24-27.
    #[test]
    fn identification_registers() {
        let sim = Sim::new();
        sim.set(REGISTER_ID, 0x0200_0000);
        sim.set(REGISTER_ARBITRATION, 0xF300_0000);
        let chip = IoApic::new(&sim, 0);
        assert_eq!(
            chip.version(),
            Version {
                version: 0x20,
                max_redirection_entry: 23
            }
        );
        assert_eq!(chip.pins(), 24);
        assert_eq!(chip.id(), 2);
        assert_eq!(
            chip.arbitration_id(),
            3,
            "the reserved top bits are not the ID"
        );
        assert_eq!(Version::decode(0x0017_0011).pins(), 24);
        // Each register read is a select of its index, then the window.
        sim.take_log();
        chip.id();
        assert_eq!(
            sim.take_log(),
            [Access::Select(0), Access::Read(0x0200_0000)]
        );
    }

    /// A chip serves the GSIs from its base, one a pin.
    #[test]
    fn pins_carry_the_gsis_from_the_base() {
        let sim = Sim::new();
        let chip = IoApic::new(&sim, 24);
        assert_eq!(chip.gsi_base(), 24);
        assert_eq!(chip.pin(23), None);
        assert_eq!(chip.pin(24), Some(0));
        assert_eq!(chip.pin(47), Some(23));
        assert_eq!(chip.pin(48), None);
    }

    /// Each field at its bits; the read-only ones decoded, never encoded.
    #[test]
    fn redirection_entries_encode_and_decode() {
        let entry = RedirectionEntry {
            vector: 0x93,
            delivery: DeliveryMode::LowestPriority,
            destination_mode: DestinationMode::Logical,
            pending: true,
            polarity: Polarity::Low,
            remote_irr: true,
            trigger: Trigger::Level,
            masked: true,
            destination: 0x0F,
        };
        assert_eq!(entry.encode(), 0x0F00_0000_0001_A993);
        assert_eq!(
            RedirectionEntry::decode(0x0F00_0000_0001_F993),
            entry,
            "the status bits read back"
        );
        assert_eq!(RedirectionEntry::MASKED.encode(), 0x1_0000);
        let nmi = RedirectionEntry {
            delivery: DeliveryMode::Nmi,
            ..RedirectionEntry::default()
        };
        assert_eq!(nmi.encode(), 0x400);
        let ext = RedirectionEntry {
            delivery: DeliveryMode::ExtInt,
            destination: 0xFF,
            ..RedirectionEntry::default()
        };
        assert_eq!(ext.encode(), 0xFF00_0000_0000_0700);
        for value in [0u64, 0x0100_0000_0000_0031, 0xFF00_0000_0001_EFFF] {
            let read_only = ENTRY_PENDING | ENTRY_REMOTE_IRR;
            assert_eq!(
                RedirectionEntry::decode(value).encode(),
                value & !read_only,
                "{value:#x}"
            );
        }
    }

    /// An entry that opens its pin is written high word first, the low word (which unmasks)
    /// last; one that shuts it, low word first. Both read back whole.
    #[test]
    fn entries_are_written_in_the_order_that_never_delivers_half_of_one() {
        let sim = Sim::new();
        let chip = chip(&sim);
        let open = RedirectionEntry {
            vector: 0x31,
            destination: 1,
            masked: false,
            ..RedirectionEntry::MASKED
        };
        chip.set_redirection(2, open);
        assert_eq!(
            sim.take_log(),
            [
                Access::Select(0x15),
                Access::Write(0x0100_0000),
                Access::Select(0x14),
                Access::Write(0x31),
            ]
        );
        assert_eq!(chip.redirection(2), open);
        sim.take_log();
        let shut = RedirectionEntry {
            destination: 3,
            masked: true,
            ..open
        };
        chip.set_redirection(2, shut);
        assert_eq!(
            sim.take_log(),
            [
                Access::Select(0x14),
                Access::Write(0x1_0031),
                Access::Select(0x15),
                Access::Write(0x0300_0000),
            ]
        );
        assert_eq!(chip.redirection(2), shut);
    }

    /// Masking and unmasking a pin changes its mask bit alone, in one read and one write of the
    /// low word; the status bits the chip owns are left to it.
    #[test]
    fn masking_keeps_the_rest_of_the_entry() {
        let sim = Sim::new();
        let chip = chip(&sim);
        let entry = RedirectionEntry {
            vector: 0x39,
            trigger: Trigger::Level,
            destination: 2,
            ..RedirectionEntry::MASKED
        };
        chip.set_redirection(9, entry);
        sim.set(0x10 + 18, sim.get(0x10 + 18) | ENTRY_REMOTE_IRR as u32);
        sim.take_log();
        chip.set_masked(9, false);
        assert_eq!(
            sim.take_log(),
            [
                Access::Select(0x22),
                Access::Read(0x1_C039),
                Access::Write(0xC039)
            ]
        );
        let read = chip.redirection(9);
        assert!(!read.masked && read.remote_irr);
        assert_eq!((read.vector, read.destination), (0x39, 2));
        chip.set_masked(9, true);
        assert!(chip.redirection(9).masked);
        chip.set_masked(0, false);
        chip.mask_all();
        assert!((0..24).all(|pin| chip.redirection(pin).masked));
    }

    /// A pin past the chip's is a caller's error, never a write to another register.
    #[test]
    #[should_panic(expected = "pin 24 past the chip's 24 pins")]
    fn a_pin_past_the_chip_is_refused() {
        let sim = Sim::new();
        chip(&sim).set_masked(24, false);
    }

    /// Four processors (test threads) programming and masking their own pins at once: the lock
    /// keeps each select with its window access, so every entry ends as its own thread left it.
    #[test]
    fn processors_programming_at_once_never_mix_their_accesses() {
        let sim = Sim::new();
        let chip = IoApic::new(&sim, 0);
        let rounds = if cfg!(miri) { 4 } else { 200 };
        std::thread::scope(|scope| {
            for thread in 0..4u8 {
                let chip = &chip;
                scope.spawn(move || {
                    for round in 0..rounds {
                        for pin in (thread..24).step_by(4) {
                            let entry = RedirectionEntry {
                                vector: 0x30 + pin,
                                destination: thread,
                                masked: round % 2 == 0,
                                ..RedirectionEntry::MASKED
                            };
                            chip.set_redirection(pin, entry);
                            chip.set_masked(pin, round % 2 != 0);
                            assert_eq!(chip.redirection(pin).vector, 0x30 + pin);
                        }
                    }
                });
            }
        });
        for pin in 0..24u8 {
            let entry = chip.redirection(pin);
            assert_eq!(
                (entry.vector, entry.destination, entry.masked),
                (0x30 + pin, pin % 4, (rounds - 1) % 2 != 0),
                "pin {pin}"
            );
        }
    }

    /// The MADT's overrides applied as halmacpi applies them, over QEMU's table (SeaBIOS, `pc`):
    /// IRQ 0 on GSI 2 at ISA's modes ("as the bus"), the PCI-routed 9 level-triggered active high,
    /// IRQ 1 on its own GSI, IRQ 2 without a line (GSI 2 is IRQ 0's).
    #[test]
    fn qemus_overrides_apply() {
        let dump = crate::hal::acpi::tables::tests::dump("qemu-pc-seabios");
        let (_, bytes) = dump.table(madt::SIGNATURE);
        let madt = Madt::parse(&Table::new(&bytes, madt::FIXED_LEN).unwrap()).unwrap();
        let line = |gsi, polarity, trigger| {
            Some(IsaLine {
                gsi,
                polarity,
                trigger,
            })
        };
        assert_eq!(isa_line(&madt, 0), line(2, Polarity::High, Trigger::Edge));
        assert_eq!(isa_line(&madt, 1), line(1, Polarity::High, Trigger::Edge));
        assert_eq!(isa_line(&madt, 2), None);
        assert_eq!(isa_line(&madt, 9), line(9, Polarity::High, Trigger::Level));
        assert_eq!(isa_line(&madt, 14), line(14, Polarity::High, Trigger::Edge));
        assert_eq!(
            isa_line(&madt, 0).unwrap().entry(0x30, 0),
            RedirectionEntry {
                vector: 0x30,
                masked: true,
                ..RedirectionEntry::default()
            }
        );
        assert_eq!(
            isa_line(&madt, 9).unwrap().entry(0x39, 1).encode(),
            0x0100_0000_0001_8039
        );
    }

    /// Every flag combination an override can carry: active low and level reach the pin; "as the
    /// bus" and the reserved encodings take ISA's active high and edge. An override onto its own
    /// number keeps its line even where another source also lands there.
    #[test]
    fn override_flags_reach_the_pin() {
        let mut madt = Madt::default();
        let mut add = |source, gsi, polarity, trigger| {
            madt.overrides
                .try_push(madt::Override {
                    bus: 0,
                    source,
                    gsi,
                    polarity,
                    trigger,
                })
                .unwrap();
        };
        add(9, 20, madt::Polarity::Low, madt::Trigger::Level);
        add(3, 3, madt::Polarity::Reserved, madt::Trigger::Reserved);
        add(4, 3, madt::Polarity::High, madt::Trigger::Edge);
        add(5, 5, madt::Polarity::Bus, madt::Trigger::Level);
        let modes = |irq| isa_line(&madt, irq).map(|l| (l.gsi, l.polarity, l.trigger));
        assert_eq!(modes(9), Some((20, Polarity::Low, Trigger::Level)));
        assert_eq!(modes(3), Some((3, Polarity::High, Trigger::Edge)));
        assert_eq!(modes(4), Some((3, Polarity::High, Trigger::Edge)));
        assert_eq!(modes(5), Some((5, Polarity::High, Trigger::Level)));
        assert_eq!(modes(20), None, "GSI 20 is IRQ 9's");
        assert_eq!(modes(6), Some((6, Polarity::High, Trigger::Edge)));
        let low = isa_line(&madt, 9).unwrap().entry(0x39, 0).encode();
        assert_eq!(
            low & (ENTRY_ACTIVE_LOW | ENTRY_LEVEL),
            ENTRY_ACTIVE_LOW | ENTRY_LEVEL
        );
    }
}
