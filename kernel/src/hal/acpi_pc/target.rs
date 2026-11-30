//! The ACPI PC on target: the APICs opened at boot, the [`Hal`] over them, and the task priority
//! the IRQL transitions write.

use core::sync::atomic::{AtomicU32, Ordering};

use super::{level_irqls, LineVectors, CLOCK_LINE, DEVICE_LINES};
use crate::dev::routing::LineVector;
use crate::hal::acpi::madt::{Madt, IO_APIC_LIMIT};
use crate::hal::standard_pc::PIC;
use crate::hal::{CivilTime, Hal, StandardPc};
use crate::hw::ioapic::{self, IoApic};
use crate::hw::lapic::{self, LocalApic, Lvt, LvtEntry, Unusable};
use crate::interrupt::irql::{Irql, IPI};
use crate::interrupt::reserved::apic;
use crate::interrupt::InterruptObject;
use crate::level::LevelIrqls;
use crate::sync::InitOnce;

/// The ACPI PC: the local APIC and the I/O APICs the MADT names, the 8259 pair masked, and the
/// standard PC's 8254, CMOS clock and display. Its state is [`APICS`] and [`LINES`], set at boot.
#[derive(Clone, Copy)]
pub struct AcpiPc;

/// The APICs, opened once at boot ([`open`]).
struct Apics {
    /// The local APIC: every access reaches the running processor's.
    local: LocalApic<lapic::Hardware>,
    /// The I/O APICs the MADT lists, in its order, those the MMIO region could map.
    io: [Option<IoApic<ioapic::Mmio>>; IO_APIC_LIMIT],
    /// The table the lines are routed by.
    madt: &'static Madt,
    /// The boot processor's APIC ID: every line's destination.
    boot_processor: u8,
}

static APICS: InitOnce<Apics> = InitOnce::new();

/// The ISA lines' vectors.
static LINES: LineVectors = LineVectors::new();

/// Local APIC errors seen (the error interrupt's count).
static ERRORS: AtomicU32 = AtomicU32::new(0);

/// The local APIC's error interrupt: its LVT entry's vector, at the IPI level (class 14).
static ERROR_OBJECT: InterruptObject =
    InterruptObject::at_level(error_service, 0, apic::ERROR, IPI, false, false);

/// Why the boot keeps the standard PC when the ACPI PC was asked for.
#[derive(Clone, Copy, Debug)]
pub enum Refusal {
    /// No MADT among the ACPI tables (or no tables).
    NoMadt,
    /// The boot processor's local APIC cannot be driven.
    LocalApic(Unusable),
    /// An APIC ID an I/O APIC's 8-bit physical destination cannot name.
    ApicId(u32),
    /// No I/O APIC the MMIO region could map.
    NoIoApic,
}

impl core::fmt::Display for Refusal {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Refusal::NoMadt => f.write_str("no MADT"),
            Refusal::LocalApic(why) => write!(f, "local apic {why}"),
            Refusal::ApicId(id) => write!(f, "apic id {id} past an 8-bit destination"),
            Refusal::NoIoApic => f.write_str("no mappable io apic"),
        }
    }
}

/// Open the APICs (halmacpi's HalpInitializePICs and HalInitializeProcessor's first half, on the
/// boot processor): the local APIC in the firmware's mode, every I/O APIC with its pins masked;
/// then hand the HAL's own line (the clock's, on the MP HAL's clock vector) and the kernel's
/// drivers' lines their vectors, in the order that ranks their levels. Interrupts masked, at boot,
/// before any other processor starts.
pub fn open() -> Result<(), Refusal> {
    let madt = crate::hal::acpi::found()
        .and_then(|tables| tables.madt.as_ref())
        .ok_or(Refusal::NoMadt)?;
    let local = lapic::open(madt.local_apic_address).map_err(Refusal::LocalApic)?;
    let id = local.id();
    let boot_processor = u8::try_from(id)
        .ok()
        .filter(|&id| id != 0xFF)
        .ok_or(Refusal::ApicId(id))?;
    let mut io = [const { None }; IO_APIC_LIMIT];
    for (slot, entry) in io.iter_mut().zip(madt.io_apics.iter()) {
        if let Some(chip) = ioapic::open(entry) {
            chip.mask_all();
            *slot = Some(chip);
        }
    }
    if io.iter().all(Option::is_none) {
        return Err(Refusal::NoIoApic);
    }
    APICS.set(Apics {
        local,
        io,
        madt,
        boot_processor,
    });
    LINES.assign(
        CLOCK_LINE,
        |_| Some(apic::CLOCK),
        |vector| program(CLOCK_LINE, vector),
    );
    for &line in DEVICE_LINES.iter().rev() {
        assert!(
            line_vector(line).is_some(),
            "ISA line {line} has no I/O APIC pin"
        );
    }
    crate::klog!(
        Debug,
        "hal",
        "hal: acpi pc: local apic id {boot_processor} ({:?}), {} io apic(s), clock {:#04x}, \
         keyboard {:#04x}, mouse {:#04x}, disk {:#04x}",
        apics().local.mode(),
        apics().io.iter().flatten().count(),
        apic::CLOCK,
        LINES.vector(1).unwrap_or(0),
        LINES.vector(12).unwrap_or(0),
        LINES.vector(14).unwrap_or(0),
    );
    Ok(())
}

fn apics() -> &'static Apics {
    APICS.get()
}

/// The I/O APIC pin that carries ISA line `line` after the overrides; none for a line with no
/// GSI of its own (IRQ 2 under an IRQ 0 override) or one no opened I/O APIC serves.
fn pin(line: u8) -> Option<(&'static IoApic<ioapic::Mmio>, u8, ioapic::IsaLine)> {
    let apics = apics();
    let isa = ioapic::isa_line(apics.madt, line)?;
    apics
        .io
        .iter()
        .flatten()
        .find_map(|chip| Some((chip, chip.pin(isa.gsi)?, isa)))
}

/// Write `line`'s redirection entry for `vector`, masked, to the boot processor.
fn program(line: u8, vector: u8) {
    if let Some((chip, pin, isa)) = pin(line) {
        chip.set_redirection(pin, isa.entry(vector, apics().boot_processor));
    }
}

/// ISA line `line`'s vector, handed out on first use with its pin programmed (masked); none for a
/// line past the ISA lines or one without a pin.
pub fn line_vector(line: u8) -> Option<u8> {
    LINES.vector(line).or_else(|| {
        pin(line)?;
        LINES.allocate(line, |vector| program(line, vector))
    })
}

/// HalGetInterruptVector's answer for ISA line `line`: its vector (allocated now if it had none),
/// the vector's class IRQL, the started processors. None when the line has no pin.
pub fn query(line: u8) -> Option<LineVector> {
    let vector = line_vector(line)?;
    Some(LineVector {
        vector,
        irql: apic::class_irql(vector)?,
        affinity: crate::processors::active(),
    })
}

/// The task priority for an IRQL transition from `from` to `to`, written when the two levels'
/// priorities differ (the software levels share one: none). Called by the level ledger, interrupts
/// masked, between the level's change and any unmask.
#[inline]
pub fn set_priority(from: Irql, to: Irql) {
    let priority = super::task_priority(to);
    if priority != super::task_priority(from) {
        apics().local.set_task_priority(priority);
    }
}

/// The local APIC's error interrupt: read the error status (which clears it) and count the
/// errors, reporting the first.
fn error_service(_object: &InterruptObject, _context: usize) -> bool {
    let status = apics().local.error_status();
    if ERRORS.fetch_add(1, Ordering::Relaxed) == 0 {
        crate::klog!(Debug, "hal", "hal: local apic error {:#x}", status.0);
    }
    true
}

/// What a vector is to the personality.
enum Source {
    /// An ISA line, through its I/O APIC pin.
    Line(&'static IoApic<ioapic::Mmio>, u8),
    /// The local APIC's error entry.
    LocalError,
    /// Nothing the personality delivers.
    None,
}

fn source(vector: u8) -> Source {
    if vector == apic::ERROR {
        return Source::LocalError;
    }
    match LINES.line(vector).and_then(pin) {
        Some((chip, pin, _)) => Source::Line(chip, pin),
        None => Source::None,
    }
}

impl Hal for AcpiPc {
    fn level_irqls(&self) -> LevelIrqls {
        let vector = |line| {
            LINES
                .vector(line)
                .expect("the boot handed the line a vector")
        };
        level_irqls(
            vector(DEVICE_LINES[0]),
            vector(DEVICE_LINES[1]),
            vector(DEVICE_LINES[2]),
        )
    }

    /// The local APIC's own entries and the 8259 pair (the lines were masked at [`open`]): the
    /// pair remapped at the standard PC's base and masked, LINT0 (its virtual wire) masked; the
    /// APIC software-enabled with its spurious vector, the error entry on its vector (masked until
    /// its object connects), the performance, timer and thermal entries masked; the task priority
    /// at the boot's level (passive: none).
    fn initialize_interrupts(&self) {
        PIC.remap();
        let local = &apics().local;
        local.mask_lvt(Lvt::Lint0, true);
        local.set_lvt(Lvt::Timer, LvtEntry::MASKED);
        local.set_lvt(Lvt::Thermal, LvtEntry::MASKED);
        local.set_lvt(
            Lvt::Performance,
            LvtEntry {
                vector: apic::PERF,
                ..LvtEntry::MASKED
            },
        );
        local.set_lvt(
            Lvt::Error,
            LvtEntry {
                vector: apic::ERROR,
                ..LvtEntry::MASKED
            },
        );
        local.enable(apic::SPURIOUS);
        // Errors latched before the entry was set (the firmware's) are read away.
        let _ = local.error_status();
        local.set_task_priority(super::task_priority(crate::pcr::pcr().current()));
    }

    /// Real for every vector the personality delivers; the 8259's spurious IRQ 7 (0x37) and any
    /// vector it never hands out are spurious, with no end-of-interrupt (the local APIC's own
    /// spurious vector has its own stub and never reaches here).
    fn begin_system_interrupt(&self, vector: u8) -> bool {
        !matches!(source(vector), Source::None)
    }

    fn end_system_interrupt(&self, _vector: u8) {
        apics().local.end_of_interrupt();
    }

    fn enable_system_interrupt(&self, vector: u8) -> bool {
        match source(vector) {
            Source::Line(chip, pin) => chip.set_masked(pin, false),
            Source::LocalError => apics().local.mask_lvt(Lvt::Error, false),
            Source::None => return false,
        }
        true
    }

    fn disable_system_interrupt(&self, vector: u8) {
        match source(vector) {
            Source::Line(chip, pin) => chip.set_masked(pin, true),
            Source::LocalError => apics().local.mask_lvt(Lvt::Error, true),
            Source::None => {}
        }
    }

    fn system_interrupt_enabled(&self, vector: u8) -> bool {
        match source(vector) {
            Source::Line(chip, pin) => !chip.redirection(pin).masked,
            Source::LocalError => !apics().local.lvt(Lvt::Error).masked,
            Source::None => false,
        }
    }

    /// The running processor's request register: an edge the I/O APIC delivered while interrupts
    /// were masked waits there.
    fn system_interrupt_requested(&self, vector: u8) -> bool {
        !matches!(source(vector), Source::None) && apics().local.requested(vector)
    }

    fn interrupts_in_service_clear(&self) -> bool {
        apics().local.in_service_clear()
    }

    /// The real-mode BIOS calls' guard: the running processor's task priority at its top, so no
    /// fixed interrupt reaches it in real mode (where the IVT would send an APIC vector into the
    /// BIOS's tables); a request meanwhile waits in its request register. The other processors'
    /// lines are untouched. The 8259 pair, which the BIOS may reprogram, is masked again after.
    fn with_lines_masked<R>(&self, f: impl FnOnce() -> R) -> R {
        let local = &apics().local;
        let saved = local.task_priority();
        local.set_task_priority(0xF0);
        let result = f();
        PIC.mask_all();
        local.set_task_priority(saved);
        result
    }

    fn set_time_increment(&self, increment: u32) {
        StandardPc.set_time_increment(increment);
    }

    fn interval_timer_count(&self) -> u16 {
        StandardPc.interval_timer_count()
    }

    fn interval_timer_period(&self) -> u16 {
        StandardPc.interval_timer_period()
    }

    fn query_real_time_clock(&self) -> Option<CivilTime> {
        StandardPc.query_real_time_clock()
    }

    fn graphics_mode_set(&self) -> bool {
        StandardPc.graphics_mode_set()
    }
}

/// The objects the personality connects for itself beside the clock: the local APIC's error
/// interrupt.
pub static OWN_OBJECTS: [&InterruptObject; 1] = [&ERROR_OBJECT];
