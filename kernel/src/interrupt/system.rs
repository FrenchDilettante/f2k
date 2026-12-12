// Not yet wired into a caller; consumed as the slices land.
#![allow(dead_code)]
//! The kernel's own interrupt wiring on target: its vector table and controller, the IDT stubs'
//! dispatch, bring-up, driver connect, and the audit.

use core::sync::atomic::{AtomicU32, Ordering};

use super::{service_interrupt, InterruptObject, Outcome, VectorTable};
use crate::cpu::idt::ExceptionFrame;
use crate::hal::{Hal, Platform, SystemInterrupts, PLATFORM};
use crate::level::{At, Clock};
use crate::pcr::pcr;

/// The kernel's vector table.
static TABLE: VectorTable = VectorTable::zeroed();

/// Spurious interrupts counted so far.
static SPURIOUS: AtomicU32 = AtomicU32::new(0);

/// The kernel's controller as the core's seam reaches it: the chosen platform's.
fn chip() -> SystemInterrupts<'static, Platform> {
    SystemInterrupts(&PLATFORM)
}

/// The interval clock's interrupt object: IRQ 0, served at the clock level, on the personality's
/// clock vector ([`crate::hal::clock_vector`], bound at [`init`]).
static CLOCK_OBJECT: InterruptObject =
    InterruptObject::at_clock(clock_service, 0, super::clock::CLOCK_VECTOR, false, false);

fn clock_service(at_clock: &mut At<Clock>, _context: usize) -> bool {
    super::clock::service(at_clock);
    true
}

/// The dispatch entry the IDT stubs call with the shared frame shape: service the interrupt the
/// frame names, then drain the deferred-work queue (the dispatch software level runs on the way
/// down, at the interrupt exit), then deliver any pending dispatch request — a quantum the tick
/// ended, or a thread the drained work readied at a higher priority. A delivered switch resumes
/// this exit when the interrupted thread next runs.
pub extern "C" fn dispatch(frame: &ExceptionFrame) {
    let vector = frame.vector as u8;
    let clock = vector == CLOCK_OBJECT.vector();
    // The performance trace samples on the clock's vector: the tick is its clock. The gate
    // masked interrupts and the ledger does not know yet (the claim tells it): the sample's
    // clock read raises and lowers through the ledger, and must not enable them on its way
    // out, so the ledger is told for the sample's length.
    #[cfg(feature = "perf-trace")]
    if clock {
        let enabled = pcr().interrupts_enabled();
        pcr().enter_gate();
        crate::perf::sample(frame);
        pcr().leave_gate(enabled);
    }
    if clock {
        let (_, cs) = frame.interrupted_pc();
        super::clock::note_interrupted_mode(cs & 3 != 0);
    }
    match service_interrupt(&TABLE, &mut chip(), vector) {
        Outcome::Served => {
            crate::interrupt::dpc::drain();
            crate::sched::dispatcher::deliver_pending();
            // A return to user code ends a terminated thread first (the exit APC's second
            // stage, which the delivery just above may have queued): it holds nothing of the
            // kernel's here.
            let (_, cs) = frame.interrupted_pc();
            if cs & 3 != 0 {
                crate::user::apc::deliver_exit();
            }
        }
        Outcome::Spurious => _ = SPURIOUS.fetch_add(1, Ordering::Relaxed),
        Outcome::Unexpected => {
            crate::klog!(
                Screen,
                "interrupt",
                "unexpected interrupt on vector {vector:#04x}; halting"
            );
            crate::bugcheck::unexpected_interrupt(vector);
        }
    }
}

/// Bring up the interrupt subsystem: program the controller and the interval timer, connect
/// the clock, and let interrupts fly.
///
/// # Safety
///
/// Boot CPU, ring 0, with interrupts disabled, before any code that expects the tick.
pub unsafe fn init() {
    // The levels: the personality's IRQL for each level type, its order checked, before any
    // object is connected or any interrupt claimed.
    crate::level::install(PLATFORM.level_irqls());
    // The controller: the device lines on the hardware vectors, every line masked.
    PLATFORM.initialize_interrupts();
    // The interval timer: the captured platform interval.
    PLATFORM.set_time_increment(super::clock::INTERVAL_100NS);
    // The wall clock's origin, read while the kernel clock still reads zero.
    crate::time::init();
    // The shared data page, its system time that reading, before the first tick updates it.
    crate::user::shared::init(crate::time::boot_filetime());

    super::clock::init();
    // The performance trace's sampling rate, if the kernel command line asks for one.
    #[cfg(feature = "perf-trace")]
    crate::perf::init();

    // The interval clock. Connected without the dispatcher lock [`connect`] takes: the boot runs
    // alone here, before any other processor starts (Windows 2000's KiInitializeKernel connects
    // each processor's clock on that processor in the same way).
    CLOCK_OBJECT.set_vector(crate::hal::clock_vector());
    let connected = TABLE.connect(&CLOCK_OBJECT, &mut chip());
    assert!(connected, "connecting the interval clock failed");
    // The personality's own interrupts (the ACPI PC's local APIC error entry).
    for object in PLATFORM.own_objects() {
        assert!(
            TABLE.connect(object, &mut chip()),
            "connecting the HAL's own interrupt failed"
        );
    }

    // Interrupts fly from here on.
    pcr().unmask_interrupts();
}

/// Connect a driver's interrupt object to its vector in the kernel table: wire the slot and
/// enable the line (see [`VectorTable::connect`]). The object is a static: the table keeps its
/// address for the kernel's lifetime.
///
/// Under the dispatcher lock, as Windows 2000's KeConnectInterrupt takes it
/// (KiLockDispatcherDatabase): the table's check-then-store of a vector's slots is one step across
/// processors, so two connecting the same vector cannot both find it free. The table's own raise
/// to the synchronize level keeps this processor's claims off a half-made change.
pub fn connect(object: &'static InterruptObject) -> bool {
    crate::level::raised::<crate::level::Dispatch, _>(|dispatch| {
        let _dispatcher = crate::sched::DISPATCHER.get(dispatch);
        TABLE.connect(object, &mut chip())
    })
}

/// Connect a driver's interrupt object to ISA line `line`: bind it to the vector the HAL's query
/// hands the line under the chosen personality (HalGetInterruptVector's answer, which a Windows
/// driver passes to KeInitializeInterrupt), then [`connect`] it. False when the personality
/// delivers no such line, or the connect fails.
pub fn connect_line(object: &'static InterruptObject, line: u8) -> bool {
    let Some(vector) = crate::hal::isa_vector(line) else {
        return false;
    };
    object.set_vector(vector);
    connect(object)
}

/// The kernel's vector table, read-only to its callers outside connect and disconnect: what
/// HalEnableSystemInterrupt consults before it unmasks a line.
pub fn table() -> &'static VectorTable {
    &TABLE
}

/// The interrupt subsystem's audit: the level transitions are balanced, no line is enabled
/// without an object, and the chip carries no stuck in-service state.
pub fn audit() -> Result<(), &'static str> {
    pcr().audit()?;
    TABLE.audit(&mut chip())
}

/// Spurious interrupts counted so far (diagnostic).
pub fn spurious_count() -> u32 {
    SPURIOUS.load(Ordering::Relaxed)
}

/// Whether the clock's line has a request the processor has not taken yet: a tick the
/// performance counter's reader must count, interrupts masked around it (no claim runs between
/// the select and the read).
pub fn clock_requested() -> bool {
    PLATFORM.system_interrupt_requested(CLOCK_OBJECT.vector())
}
