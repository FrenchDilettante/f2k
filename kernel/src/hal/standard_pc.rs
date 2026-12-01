//! The standard PC personality (hal.dll): the 8259A interrupt controller pair, the 8254 interval
//! timer's channel 0, the CMOS real-time clock, and the VESA BIOS's display modes. The kernel's
//! platform unless the boot chooses the ACPI PC ([`super::Platform`]).

use super::{CivilTime, Hal, LevelIrqls, Ports, FIRST_VECTOR, LAST_VECTOR};
use crate::hw::pic::{self, Pic, Verdict};
use crate::hw::{pit, rtc, vbe};

/// The platform's interrupt controller: the 8259A pair, remapped to the vector band. The ACPI PC
/// keeps it remapped and masked ([`super::acpi_pc`]).
pub(super) static PIC: Pic<Ports> =
    Pic::new(Ports, pic::MASTER_VECTOR_BASE, pic::SLAVE_VECTOR_BASE);

/// A standard PC: the 8259A interrupt controller pair, the 8254 interval timer's channel 0,
/// the CMOS real-time clock, and the VESA BIOS's display modes. Its state is the chips'
/// (and the drivers' statics), so it is a unit.
#[derive(Clone, Copy)]
pub struct StandardPc;

/// Whether the pair delivers `vector`: the standard PC's sixteen lines, the first of the
/// interrupt core's band. The rest of the band is the MP HAL's.
fn delivered(vector: u8) -> bool {
    (FIRST_VECTOR..=LAST_VECTOR).contains(&vector)
}

impl Hal for StandardPc {
    fn level_irqls(&self) -> LevelIrqls {
        LevelIrqls::STANDARD_PC
    }

    fn initialize_interrupts(&self) {
        PIC.remap();
    }

    /// A vector the pair never delivers (raised by no line) is dropped as spurious, with
    /// nothing acknowledged.
    fn begin_system_interrupt(&self, vector: u8) -> bool {
        if !delivered(vector) {
            return false;
        }
        match PIC.claim(vector) {
            Verdict::Real => true,
            Verdict::SpuriousNoEoi | Verdict::SpuriousCascadeEnded => false,
        }
    }

    fn end_system_interrupt(&self, vector: u8) {
        PIC.end_of_interrupt(vector);
    }

    fn enable_system_interrupt(&self, vector: u8) -> bool {
        if !delivered(vector) {
            return false;
        }
        PIC.unmask(vector);
        true
    }

    fn disable_system_interrupt(&self, vector: u8) {
        if delivered(vector) {
            PIC.mask(vector);
        }
    }

    fn system_interrupt_enabled(&self, vector: u8) -> bool {
        delivered(vector) && PIC.is_unmasked(vector)
    }

    fn system_interrupt_requested(&self, vector: u8) -> bool {
        delivered(vector) && PIC.requested(vector)
    }

    fn interrupts_in_service_clear(&self) -> bool {
        PIC.in_service_clear()
    }

    /// The real-mode BIOS calls' guard: the BIOS's vector table sends the remapped hardware
    /// vectors to its default handlers, which end no interrupt, so no line may be taken while
    /// it runs.
    ///
    /// A HAL fact: the 8259 pair is the uniprocessor HAL's, and the save and restore lean on
    /// its one processor (a line another processor enabled or disabled during the BIOS run
    /// would be undone by the restore, or taken by the BIOS meanwhile). Not locked here, since
    /// no lock makes a global mask right on more processors: what the guard needs there is
    /// only that no interrupt reaches the processor in real mode, which the MP HAL's I/O APIC
    /// routing gives without touching the other processors' lines. Phase 4 (multicore.md),
    /// with the VBE trampoline's low identity window in the shared boot directory.
    fn with_lines_masked<R>(&self, f: impl FnOnce() -> R) -> R {
        let saved = PIC.line_masks();
        PIC.mask_all();
        let result = f();
        PIC.set_line_masks(saved);
        result
    }

    fn set_time_increment(&self, increment: u32) {
        pit::program_interval(&mut Ports, pit::divisor_for_100ns(increment));
    }

    fn interval_timer_count(&self) -> u16 {
        pit::read_count(&mut Ports)
    }

    fn interval_timer_period(&self) -> u16 {
        pit::programmed_divisor()
    }

    fn query_real_time_clock(&self) -> Option<CivilTime> {
        rtc::read(&mut Ports)
    }

    fn graphics_mode_set(&self) -> bool {
        vbe::graphics_mode_set()
    }
}

/// What the irq-smoke diagnostic reports of the interval timer: the programming the boot
/// asks for, and the chip's own report of it.
#[cfg(feature = "test-hooks")]
pub struct TimerProgramming {
    /// The control word the boot programs, decoded.
    pub programmed: pit::Programming,
    /// The platform's default divisor.
    pub divisor: u16,
    /// The platform's default period, in 100 ns units.
    pub interval: u32,
    /// Channel 0's read-back status, decoded.
    pub status: pit::Programming,
}

/// The platform's own diagnostics, beside the interface: the chips' programming as the
/// irq-smoke diagnostic reports it.
#[cfg(feature = "test-hooks")]
impl StandardPc {
    /// The vector bases the controller pair was remapped to: (master, slave).
    pub fn vector_bases(&self) -> (u8, u8) {
        PIC.vector_bases()
    }

    /// The pair's interrupt mask registers, (master, slave): a set bit is a disabled line.
    pub fn line_masks(&self) -> (u8, u8) {
        PIC.line_masks()
    }

    /// The interval timer's programming, read back from the chip where it can be.
    pub fn timer_programming(&self) -> TimerProgramming {
        TimerProgramming {
            programmed: pit::Programming::decode(pit::MODE2_LO_HIBYTE),
            divisor: pit::INTERVAL_DIVISOR,
            interval: pit::INTERVAL_100NS,
            status: pit::Programming::decode(pit::read_back_status(&mut Ports)),
        }
    }
}
