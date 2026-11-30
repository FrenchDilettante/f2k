//! The local APIC: each processor's own interrupt controller, the multiprocessor HALs' (halmps,
//! halmacpi) half of the APIC pair beside the I/O APIC ([`super::ioapic`]).
//!
//! One driver, two register backends behind [`Registers`], chosen once per boot:
//!
//! - **xAPIC:** the registers are a 4 KiB page of memory-mapped I/O at the MADT's local APIC
//!   address, each a 32-bit word at a 16-byte-aligned offset ([`Register::offset`]);
//! - **x2APIC:** the same registers as model-specific registers from 0x800, one per offset
//!   ([`Register::msr`]); the ID register then holds a full 32-bit ID where the xAPIC's holds 8
//!   bits in its top byte.
//!
//! The firmware's choice is kept ([`choose`]): x2APIC when it left IA32_APIC_BASE's EXTD bit set
//! (a machine with APIC IDs above 254 must), xAPIC otherwise. Windows 2000's HALs know only the
//! xAPIC; switching an xAPIC into x2APIC mode is not this driver's to do, and leaving x2APIC mode
//! needs the APIC globally disabled first, which loses its state, so neither direction is taken.
//!
//! **Per processor.** Every processor's local APIC answers at the same physical address and the
//! same MSRs: an access reaches the APIC of the processor that makes it, never another's. One
//! handle ([`LocalApic`]) therefore serves every processor (the xAPIC page is mapped once, shared
//! by every address space), and what it reads or writes is the running processor's. A caller must
//! not move between processors in the middle of what it means to do to one APIC: the HAL's paths
//! run with interrupts masked or at DISPATCH_LEVEL and above, where the thread stays put. The one
//! multi-access operation here, the error status read, masks interrupts itself.
//!
//! **Interprocessor interrupts (later, multicore phase 4).** The interrupt command register is the
//! one register whose shape differs between the modes: two xAPIC words (the destination in the
//! high word's top byte, written first; the low word's write sends, then delivery status is polled)
//! against one 64-bit x2APIC MSR at 0x830 (the destination in the high half, 32 bits wide; the
//! write sends, no status to poll, and WRMSR to it is not serializing, so a fence orders memory
//! before it). It joins [`Registers`] as one more operation, `send(destination, low)`, each
//! backend writing its own shape: nothing here changes around it.

// The ACPI PC personality (hal::acpi_pc) drives most of it; the timer's registers wait for slice
// T1, and some readers are the apic-smoke report's alone.
#![cfg_attr(not(test), allow(dead_code, unused_imports))]

use core::fmt;

/// A local APIC register, named by its xAPIC offset.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u16)]
pub enum Register {
    Id = 0x020,
    Version = 0x030,
    TaskPriority = 0x080,
    EndOfInterrupt = 0x0B0,
    Spurious = 0x0F0,
    // The in-service register: 256 bits, one a vector, in eight words.
    InService0 = 0x100,
    InService1 = 0x110,
    InService2 = 0x120,
    InService3 = 0x130,
    InService4 = 0x140,
    InService5 = 0x150,
    InService6 = 0x160,
    InService7 = 0x170,
    // The interrupt request register: accepted and not yet delivered, the same layout.
    Request0 = 0x200,
    Request1 = 0x210,
    Request2 = 0x220,
    Request3 = 0x230,
    Request4 = 0x240,
    Request5 = 0x250,
    Request6 = 0x260,
    Request7 = 0x270,
    ErrorStatus = 0x280,
    LvtTimer = 0x320,
    LvtThermal = 0x330,
    LvtPerformance = 0x340,
    LvtLint0 = 0x350,
    LvtLint1 = 0x360,
    LvtError = 0x370,
    TimerInitialCount = 0x380,
    TimerCurrentCount = 0x390,
    TimerDivide = 0x3E0,
}

impl Register {
    /// The register's offset in the xAPIC page.
    pub const fn offset(self) -> u32 {
        self as u32
    }

    /// The register's x2APIC MSR: 0x800 plus the xAPIC offset over 16.
    pub const fn msr(self) -> u32 {
        X2APIC_MSR_BASE + (self as u32 >> 4)
    }
}

/// The in-service register's words, vector 0-31 first.
const IN_SERVICE: [Register; 8] = [
    Register::InService0,
    Register::InService1,
    Register::InService2,
    Register::InService3,
    Register::InService4,
    Register::InService5,
    Register::InService6,
    Register::InService7,
];

/// The interrupt request register's words, vector 0-31 first.
const REQUEST: [Register; 8] = [
    Register::Request0,
    Register::Request1,
    Register::Request2,
    Register::Request3,
    Register::Request4,
    Register::Request5,
    Register::Request6,
    Register::Request7,
];

/// The first x2APIC MSR.
pub const X2APIC_MSR_BASE: u32 = 0x800;

/// IA32_APIC_BASE: the APIC's physical base, its global enable, x2APIC mode, and the BSP flag.
pub const IA32_APIC_BASE: u32 = 0x1B;
/// IA32_APIC_BASE's bootstrap-processor flag.
pub const APIC_BASE_BSP: u64 = 1 << 8;
/// IA32_APIC_BASE's x2APIC mode (EXTD).
pub const APIC_BASE_EXTD: u64 = 1 << 10;
/// IA32_APIC_BASE's global enable.
pub const APIC_BASE_ENABLE: u64 = 1 << 11;
/// IA32_APIC_BASE's base address field: bits 12 to 51 (the architecture's widest physical
/// address; the bits past a processor's own width read zero).
const APIC_BASE_ADDRESS: u64 = 0x000F_FFFF_FFFF_F000;

/// CPUID leaf 1's EDX: an on-chip local APIC.
pub const CPUID_EDX_APIC: u32 = 1 << 9;
/// CPUID leaf 1's ECX: x2APIC mode available.
pub const CPUID_ECX_X2APIC: u32 = 1 << 21;

/// How the local APIC reaches its registers.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    /// Memory-mapped, at the local APIC address.
    XApic,
    /// Model-specific registers from 0x800.
    X2Apic,
}

/// Why the processor's local APIC cannot be driven: the machine keeps the 8259 personality.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Unusable {
    /// CPUID reports no on-chip local APIC.
    NoApic,
    /// IA32_APIC_BASE's global enable is clear: the firmware turned the APIC off (on some
    /// processors only a reset turns it back on).
    Disabled,
    /// IA32_APIC_BASE says x2APIC mode while CPUID says the processor has none.
    Inconsistent,
    /// The xAPIC page lies where the kernel cannot map it (above 4 GiB without PAE), or the MMIO
    /// region is full.
    Unmappable(u64),
}

impl fmt::Display for Unusable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Unusable::NoApic => f.write_str("no local apic"),
            Unusable::Disabled => f.write_str("disabled by the firmware"),
            Unusable::Inconsistent => f.write_str("x2apic mode without x2apic support"),
            Unusable::Unmappable(at) => write!(f, "not mappable at {at:#x}"),
        }
    }
}

/// The mode the firmware left the processor's local APIC in, from CPUID leaf 1's ECX and EDX and
/// IA32_APIC_BASE: the mode the driver keeps.
pub fn choose(cpuid_ecx: u32, cpuid_edx: u32, apic_base: u64) -> Result<Mode, Unusable> {
    if cpuid_edx & CPUID_EDX_APIC == 0 {
        Err(Unusable::NoApic)
    } else if apic_base & APIC_BASE_ENABLE == 0 {
        Err(Unusable::Disabled)
    } else if apic_base & APIC_BASE_EXTD == 0 {
        Ok(Mode::XApic)
    } else if cpuid_ecx & CPUID_ECX_X2APIC != 0 {
        Ok(Mode::X2Apic)
    } else {
        Err(Unusable::Inconsistent)
    }
}

/// The xAPIC page's physical address in IA32_APIC_BASE.
pub fn base_address(apic_base: u64) -> u64 {
    apic_base & APIC_BASE_ADDRESS
}

/// The xAPIC page to map: the MADT's local APIC address (halmacpi maps the table's), or when the
/// table gives none, IA32_APIC_BASE's.
pub fn page_address(madt_address: u64, apic_base: u64) -> u64 {
    if madt_address != 0 {
        madt_address
    } else {
        base_address(apic_base)
    }
}

/// A local APIC's registers: each read or write reaches the running processor's APIC.
pub trait Registers {
    /// How the registers are reached, which decides the ID register's width.
    fn mode(&self) -> Mode;
    fn read(&self, register: Register) -> u32;
    fn write(&self, register: Register, value: u32);
}

/// The local APIC driver: the running processor's APIC through `R`.
pub struct LocalApic<R: Registers> {
    registers: R,
}

impl<R: Registers> LocalApic<R> {
    pub const fn new(registers: R) -> Self {
        Self { registers }
    }

    pub fn mode(&self) -> Mode {
        self.registers.mode()
    }

    /// The running processor's APIC ID: the ID register's top byte in xAPIC mode (as the MADT's
    /// type-0 entries give it), the whole register in x2APIC mode (as type-9 entries do).
    pub fn id(&self) -> u32 {
        let value = self.registers.read(Register::Id);
        match self.mode() {
            Mode::XApic => value >> 24,
            Mode::X2Apic => value,
        }
    }

    pub fn version(&self) -> Version {
        Version::decode(self.registers.read(Register::Version))
    }

    /// The task priority: interrupts of a priority class (vector over 16) at or below its class
    /// (bits 7-4) are held. The APIC personality keeps the IRQL here, as halmps does.
    pub fn task_priority(&self) -> u8 {
        self.registers.read(Register::TaskPriority) as u8
    }

    pub fn set_task_priority(&self, priority: u8) {
        self.registers
            .write(Register::TaskPriority, u32::from(priority));
    }

    /// End the highest-priority interrupt in service. The value written is 0: in x2APIC mode any
    /// other is a general-protection fault.
    pub fn end_of_interrupt(&self) {
        self.registers.write(Register::EndOfInterrupt, 0);
    }

    /// Whether `vector` has been accepted and waits to be delivered: its bit in the interrupt
    /// request register (a line's request the processor has not taken yet).
    pub fn requested(&self, vector: u8) -> bool {
        let word = self.registers.read(REQUEST[usize::from(vector / 32)]);
        word >> (vector % 32) & 1 != 0
    }

    /// Whether no interrupt is in service: the in-service register clear, every end given.
    pub fn in_service_clear(&self) -> bool {
        IN_SERVICE
            .iter()
            .all(|&register| self.registers.read(register) == 0)
    }

    pub fn spurious(&self) -> Spurious {
        Spurious::decode(self.registers.read(Register::Spurious))
    }

    pub fn set_spurious(&self, spurious: Spurious) {
        self.registers.write(Register::Spurious, spurious.encode());
    }

    /// Software-enable the APIC with spurious interrupts on `vector` (focus checking on, EOI
    /// broadcast as reset leaves it), as HalInitializeProcessor does on each processor.
    pub fn enable(&self, vector: u8) {
        self.set_spurious(Spurious {
            vector,
            enabled: true,
            ..Spurious::default()
        });
    }

    pub fn lvt(&self, lvt: Lvt) -> LvtEntry {
        LvtEntry::decode(lvt, self.registers.read(lvt.register()))
    }

    pub fn set_lvt(&self, lvt: Lvt, entry: LvtEntry) {
        self.registers.write(lvt.register(), entry.encode(lvt));
    }

    /// Set or clear one LVT entry's mask, keeping the rest.
    pub fn mask_lvt(&self, lvt: Lvt, masked: bool) {
        let entry = self.lvt(lvt);
        self.set_lvt(lvt, LvtEntry { masked, ..entry });
    }

    /// Start (non-zero) or stop (zero) the timer's count from `count`.
    pub fn set_timer_initial_count(&self, count: u32) {
        self.registers.write(Register::TimerInitialCount, count);
    }

    pub fn timer_initial_count(&self) -> u32 {
        self.registers.read(Register::TimerInitialCount)
    }

    pub fn timer_current_count(&self) -> u32 {
        self.registers.read(Register::TimerCurrentCount)
    }

    pub fn set_timer_divide(&self, divide: Divide) {
        self.registers.write(Register::TimerDivide, divide.encode());
    }

    pub fn timer_divide(&self) -> Divide {
        Divide::decode(self.registers.read(Register::TimerDivide))
    }

    /// The errors latched since the last read. The register updates on a write (of 0) and then
    /// reads what it latched, so the pair runs with interrupts masked: both accesses reach the same
    /// processor's APIC, and no interrupt handler's own read comes between them.
    pub fn error_status(&self) -> ErrorStatus {
        let _masked = crate::pcr::pcr().mask_guard();
        self.registers.write(Register::ErrorStatus, 0);
        ErrorStatus(self.registers.read(Register::ErrorStatus))
    }
}

pub use fields::{
    DeliveryMode,
    Divide,
    ErrorStatus,
    Lvt,
    LvtEntry,
    Polarity,
    Spurious,
    TimerMode,
    Trigger,
    Version,
};
#[cfg(all(target_arch = "x86", feature = "apic-smoke"))]
pub use target::smoke;
#[cfg(target_arch = "x86")]
pub use target::{open, Hardware};

mod fields;
#[cfg(target_arch = "x86")]
mod target;

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::BTreeMap;
    use std::vec::Vec;

    use super::*;

    /// A simulated local APIC's register file in either mode: what each register holds, with the
    /// hardware's rules for the ones that are not plain storage (read-only, write-only, the error
    /// status's latch), and every access, as the MMIO offset or the MSR it would reach.
    struct Sim {
        mode: Mode,
        registers: RefCell<BTreeMap<u16, u32>>,
        /// Errors raised since the last latch, moved into the readable register by a write.
        raised: RefCell<u32>,
        eois: RefCell<u32>,
        accesses: RefCell<Vec<(char, u32, u32)>>,
    }

    impl Sim {
        /// An APIC as reset and the firmware leave it: ID `id`, version 0x14 with six LVT entries
        /// (QEMU's), every LVT entry masked, the spurious vector 0xFF, software-disabled.
        fn new(mode: Mode, id: u32) -> Self {
            let id = match mode {
                Mode::XApic => id << 24,
                Mode::X2Apic => id,
            };
            let mut registers = BTreeMap::new();
            registers.insert(Register::Id as u16, id);
            registers.insert(Register::Version as u16, 0x0005_0014);
            registers.insert(Register::Spurious as u16, 0xFF);
            for lvt in [
                Lvt::Timer,
                Lvt::Thermal,
                Lvt::Performance,
                Lvt::Lint0,
                Lvt::Lint1,
                Lvt::Error,
            ] {
                registers.insert(lvt.register() as u16, LvtEntry::MASKED.encode(lvt));
            }
            Self {
                mode,
                registers: RefCell::new(registers),
                raised: RefCell::new(0),
                eois: RefCell::new(0),
                accesses: RefCell::new(Vec::new()),
            }
        }

        /// The address an access to `register` reaches in this mode.
        fn address(&self, register: Register) -> u32 {
            match self.mode {
                Mode::XApic => register.offset(),
                Mode::X2Apic => register.msr(),
            }
        }

        fn held(&self, register: Register) -> u32 {
            self.registers
                .borrow()
                .get(&(register as u16))
                .copied()
                .unwrap_or(0)
        }
    }

    impl Registers for &Sim {
        fn mode(&self) -> Mode {
            self.mode
        }

        fn read(&self, register: Register) -> u32 {
            let value = match register {
                Register::EndOfInterrupt => 0,
                _ => self.held(register),
            };
            self.accesses
                .borrow_mut()
                .push(('r', self.address(register), value));
            value
        }

        fn write(&self, register: Register, value: u32) {
            self.accesses
                .borrow_mut()
                .push(('w', self.address(register), value));
            let mut registers = self.registers.borrow_mut();
            match register {
                Register::Version | Register::TimerCurrentCount => {}
                // x2APIC's ID is read only; the xAPIC's may be written.
                Register::Id if self.mode == Mode::X2Apic => {}
                Register::EndOfInterrupt => {
                    assert!(
                        self.mode == Mode::XApic || value == 0,
                        "x2APIC EOI of non-zero: #GP"
                    );
                    *self.eois.borrow_mut() += 1;
                }
                Register::ErrorStatus => {
                    let raised = core::mem::take(&mut *self.raised.borrow_mut());
                    registers.insert(register as u16, raised);
                }
                Register::TimerInitialCount => {
                    registers.insert(register as u16, value);
                    registers.insert(Register::TimerCurrentCount as u16, value);
                }
                _ => {
                    registers.insert(register as u16, value);
                }
            }
        }
    }

    /// Every register's MSR is 0x800 plus its offset over 16, the layout the SDM's x2APIC table
    /// lists.
    #[test]
    fn x2apic_msrs_follow_the_xapic_offsets() {
        let expected = [
            (Register::Id, 0x020, 0x802),
            (Register::Version, 0x030, 0x803),
            (Register::TaskPriority, 0x080, 0x808),
            (Register::EndOfInterrupt, 0x0B0, 0x80B),
            (Register::Spurious, 0x0F0, 0x80F),
            (Register::ErrorStatus, 0x280, 0x828),
            (Register::LvtTimer, 0x320, 0x832),
            (Register::LvtThermal, 0x330, 0x833),
            (Register::LvtPerformance, 0x340, 0x834),
            (Register::LvtLint0, 0x350, 0x835),
            (Register::LvtLint1, 0x360, 0x836),
            (Register::LvtError, 0x370, 0x837),
            (Register::TimerInitialCount, 0x380, 0x838),
            (Register::TimerCurrentCount, 0x390, 0x839),
            (Register::TimerDivide, 0x3E0, 0x83E),
        ];
        for (register, offset, msr) in expected {
            assert_eq!(register.offset(), offset, "{register:?}");
            assert_eq!(register.msr(), msr, "{register:?}");
        }
    }

    /// The mode is the firmware's: no APIC, a disabled one, and x2APIC mode without x2APIC are
    /// refused; EXTD picks x2APIC; x2APIC support alone does not.
    #[test]
    fn the_firmwares_mode_is_kept() {
        let base = 0xFEE0_0000 | APIC_BASE_ENABLE | APIC_BASE_BSP;
        let both = (CPUID_ECX_X2APIC, CPUID_EDX_APIC);
        assert_eq!(choose(both.0, 0, base), Err(Unusable::NoApic));
        assert_eq!(
            choose(both.0, both.1, base & !APIC_BASE_ENABLE),
            Err(Unusable::Disabled)
        );
        assert_eq!(choose(both.0, both.1, base), Ok(Mode::XApic));
        assert_eq!(choose(0, both.1, base), Ok(Mode::XApic));
        assert_eq!(
            choose(both.0, both.1, base | APIC_BASE_EXTD),
            Ok(Mode::X2Apic)
        );
        assert_eq!(
            choose(0, both.1, base | APIC_BASE_EXTD),
            Err(Unusable::Inconsistent)
        );
    }

    /// The page is the MADT's address, IA32_APIC_BASE's only when the table gives none; the MSR's
    /// base keeps bits 12-51 (a page above 4 GiB is named as it is, not cut).
    #[test]
    fn the_page_address_comes_from_the_madt_first() {
        let msr = 0x0000_0012_3456_7000 | APIC_BASE_ENABLE | APIC_BASE_BSP | APIC_BASE_EXTD;
        assert_eq!(base_address(msr), 0x12_3456_7000);
        assert_eq!(page_address(0xFEE0_0000, msr), 0xFEE0_0000);
        assert_eq!(page_address(0, msr), 0x12_3456_7000);
        assert_eq!(base_address(u64::MAX), 0x000F_FFFF_FFFF_F000);
    }

    /// The ID's width is the mode's: the top byte of an xAPIC's register, all 32 bits of an
    /// x2APIC's (an ID past 255 survives).
    #[test]
    fn the_id_is_read_at_the_modes_width() {
        let sim = Sim::new(Mode::XApic, 0x0F);
        assert_eq!(LocalApic::new(&sim).id(), 0x0F);
        sim.registers
            .borrow_mut()
            .insert(Register::Id as u16, 0x0300_00AB); // reserved low bits set
        assert_eq!(LocalApic::new(&sim).id(), 3);

        let sim = Sim::new(Mode::X2Apic, 0x1_0203);
        let apic = LocalApic::new(&sim);
        assert_eq!(apic.id(), 0x1_0203);
        assert_eq!(apic.mode(), Mode::X2Apic);
        assert_eq!(sim.accesses.borrow()[0], ('r', 0x802, 0x1_0203));
    }

    /// The version register: the version, the highest LVT entry, the EOI-broadcast bit.
    #[test]
    fn the_version_register_decodes() {
        let sim = Sim::new(Mode::XApic, 0);
        let version = LocalApic::new(&sim).version();
        assert_eq!(
            version,
            Version {
                version: 0x14,
                max_lvt: 5,
                eoi_broadcast_suppression: false
            }
        );
        assert!(version.integrated());
        let modern = Version::decode(0x0106_0015);
        assert_eq!(
            (modern.max_lvt, modern.eoi_broadcast_suppression),
            (6, true)
        );
        assert!(!Version::decode(0x0003_0001).integrated(), "an 82489DX");
    }

    /// The task priority is the register's low byte; the EOI writes 0, in either mode.
    #[test]
    fn task_priority_and_eoi() {
        for mode in [Mode::XApic, Mode::X2Apic] {
            let sim = Sim::new(mode, 0);
            let apic = LocalApic::new(&sim);
            apic.set_task_priority(0x41);
            assert_eq!(apic.task_priority(), 0x41);
            apic.end_of_interrupt();
            apic.end_of_interrupt();
            assert_eq!(*sim.eois.borrow(), 2);
            let eoi = match mode {
                Mode::XApic => 0xB0,
                Mode::X2Apic => 0x80B,
            };
            assert_eq!(
                sim.accesses.borrow().last().copied(),
                Some(('w', eoi, 0)),
                "{mode:?}"
            );
        }
    }

    /// Enabling writes the vector and the software enable alone; each flag has its bit.
    /// The request and in-service registers: a vector's bit in its word, through either backend.
    #[test]
    fn the_request_and_in_service_bits_read_by_vector() {
        for mode in [Mode::XApic, Mode::X2Apic] {
            let sim = Sim::new(mode, 0);
            sim.registers
                .borrow_mut()
                .insert(Register::Request6 as u16, 1 << (0xD1 % 32));
            let apic = LocalApic::new(&sim);
            assert!(apic.requested(0xD1));
            assert!(!apic.requested(0xD0));
            assert!(!apic.requested(0xB1));
            assert!(apic.in_service_clear());
            sim.registers
                .borrow_mut()
                .insert(Register::InService5 as u16, 1 << (0xB1 % 32));
            assert!(!apic.in_service_clear());
        }
    }

    #[test]
    fn the_spurious_register_enables_the_apic() {
        let sim = Sim::new(Mode::XApic, 0);
        let apic = LocalApic::new(&sim);
        assert!(!apic.spurious().enabled);
        apic.enable(0xFF);
        assert_eq!(sim.held(Register::Spurious), 0x1FF);
        assert_eq!(
            apic.spurious(),
            Spurious {
                vector: 0xFF,
                enabled: true,
                ..Spurious::default()
            }
        );
        let all = Spurious {
            vector: 0x1F,
            enabled: true,
            focus_checking_disabled: true,
            suppress_eoi_broadcast: true,
        };
        assert_eq!(all.encode(), 0x131F);
        assert_eq!(Spurious::decode(0x131F), all);
    }

    /// LINT0 as the firmware leaves it on a PC (ExtINT, the 8259 pair's virtual wire) and LINT1 as
    /// NMI read back; masking one entry keeps its other fields.
    #[test]
    fn lvt_entries_read_back_and_mask() {
        let sim = Sim::new(Mode::XApic, 0);
        let apic = LocalApic::new(&sim);
        for lvt in [Lvt::Timer, Lvt::Lint0, Lvt::Lint1, Lvt::Error] {
            assert_eq!(apic.lvt(lvt), LvtEntry::MASKED, "{lvt:?} after reset");
        }
        let ext = LvtEntry {
            delivery: DeliveryMode::ExtInt,
            masked: false,
            ..LvtEntry::default()
        };
        apic.set_lvt(Lvt::Lint0, ext);
        apic.set_lvt(
            Lvt::Lint1,
            LvtEntry {
                delivery: DeliveryMode::Nmi,
                ..LvtEntry::default()
            },
        );
        assert_eq!(sim.held(Register::LvtLint0), 0x700);
        assert_eq!(sim.held(Register::LvtLint1), 0x400);
        apic.mask_lvt(Lvt::Lint0, true);
        assert_eq!(sim.held(Register::LvtLint0), 0x0001_0700);
        assert_eq!(
            apic.lvt(Lvt::Lint0),
            LvtEntry {
                masked: true,
                ..ext
            }
        );
        apic.mask_lvt(Lvt::Lint0, false);
        assert_eq!(apic.lvt(Lvt::Lint0), ext);
    }

    /// The timer: divide, a periodic entry, the initial count (which starts the current count);
    /// in x2APIC mode the same writes reach the MSRs.
    #[test]
    fn the_timer_programs_through_either_backend() {
        for mode in [Mode::XApic, Mode::X2Apic] {
            let sim = Sim::new(mode, 0);
            let apic = LocalApic::new(&sim);
            apic.set_timer_divide(Divide::By16);
            apic.set_lvt(
                Lvt::Timer,
                LvtEntry {
                    vector: 0xD1,
                    timer: TimerMode::Periodic,
                    ..LvtEntry::default()
                },
            );
            apic.set_timer_initial_count(100_000);
            assert_eq!(apic.timer_divide(), Divide::By16);
            assert_eq!(apic.timer_initial_count(), 100_000);
            assert_eq!(apic.timer_current_count(), 100_000);
            apic.set_timer_initial_count(0);
            let writes: Vec<_> = sim
                .accesses
                .borrow()
                .iter()
                .filter(|a| a.0 == 'w')
                .map(|a| (a.1, a.2))
                .collect();
            let expected = match mode {
                Mode::XApic => [(0x3E0, 3), (0x320, 0x2_00D1), (0x380, 100_000), (0x380, 0)],
                Mode::X2Apic => [(0x83E, 3), (0x832, 0x2_00D1), (0x838, 100_000), (0x838, 0)],
            };
            assert_eq!(writes, expected, "{mode:?}");
        }
    }

    /// The error status is a write then a read: the write latches what was raised, the read
    /// returns it, and the next pair finds it clear.
    #[test]
    fn the_error_status_latches_on_a_write() {
        let sim = Sim::new(Mode::XApic, 0);
        let apic = LocalApic::new(&sim);
        assert!(apic.error_status().is_clear());
        *sim.raised.borrow_mut() = ErrorStatus::RECEIVE_ILLEGAL_VECTOR | ErrorStatus::SEND_ACCEPT;
        let status = apic.error_status();
        assert_eq!(status, ErrorStatus(0x44));
        assert!(apic.error_status().is_clear());
        let accesses = sim.accesses.borrow();
        assert_eq!(&accesses[2..4], &[('w', 0x280, 0), ('r', 0x280, 0x44)]);
    }
}
