//! The diagnostic boots: each runs at its place in the boot sequence when the kernel command line
//! arms its test hook (`testhook=<name>`, in a build with the `test-hooks` feature: see
//! [`super::testhook`]), and is nothing otherwise. The fault tests never return (their faults
//! halt); the smoke runs fall through to the normal boot, proving it coexists with what they
//! exercised.

#[cfg(all(target_arch = "x86", feature = "test-hooks"))]
use super::{
    subsys::Subsystem,
    testhook::{self, Hook},
};

/// The subsystems the armed diagnostic boot needs, beside the base profile: a boot that selects
/// its subsystems (`subsys=`) starts these too, so a diagnostic never runs against a subsystem the
/// selection left out (none without a test hook armed).
#[cfg(target_arch = "x86")]
pub fn needs() -> u32 {
    #[cfg(feature = "test-hooks")]
    if let Some(hook) = testhook::armed() {
        return hook_needs(hook);
    }
    0
}

/// The subsystems `hook`'s diagnostic needs beside the base profile.
#[cfg(all(target_arch = "x86", feature = "test-hooks"))]
fn hook_needs(hook: Hook) -> u32 {
    match hook {
        // The IDE disk's diagnostic, and the exit during one of its reads.
        Hook::DiskSmoke | Hook::FaultExitio => Subsystem::Ide.bit(),
        // A disk interrupt held behind the keyboard's.
        Hook::NestSmoke => Subsystem::Ide.bit() | Subsystem::Keyboard.bit(),
        // The i8042 driver (the keyboard's subsystem) brings the mouse up too.
        Hook::KbdSmoke | Hook::MouseSmoke => Subsystem::Keyboard.bit(),
        // The callbacks run from winsta's first win32k service.
        Hook::CallbackSmoke => Subsystem::WinSta.bit() | Subsystem::Fonts.bit(),
        _ => 0,
    }
}

/// The diagnostic boot at the end of the boot's `phase`, once its subsystems are started: the CPU
/// faults' after the memory's (the first phase after the command line that arms them is captured,
/// the memory row's work), the interrupts' after the interrupts' and the scheduler's, the devices'
/// after the devices'.
#[cfg(target_arch = "x86")]
pub fn after(phase: super::subsys::Phase) {
    use super::subsys::Phase;
    match phase {
        Phase::Memory => cpu_faults(),
        Phase::Interrupts => interrupts(),
        Phase::Devices => devices(),
        Phase::Late => late(),
        Phase::Processor | Phase::Executive => {}
    }
}

/// Test-only fault injection, once the CPU tables and the memory are up (the command line that
/// arms it read: [`super::testhook`]), before the executive: raise an exception to exercise the
/// stubs and the COM1 dump on target. The diagnostics prove the CPU did not write to the GDT and
/// pin the pre-fault ESP.
#[cfg(target_arch = "x86")]
pub fn cpu_faults() {
    #[cfg(feature = "test-hooks")]
    if testhook::is(Hook::FaultUd) || testhook::is(Hook::FaultGp) {
        use core::arch::asm;

        crate::klog!(
            Debug,
            "smoke",
            "GDT after load: {:#018x} {:#018x}",
            crate::cpu::gdt::debug_descriptor(1),
            crate::cpu::gdt::debug_descriptor(2)
        );
        let esp: u32;
        // SAFETY: copying ESP into a register reads no memory and changes no state.
        unsafe { asm!("mov {}, esp", out(reg) esp, options(nomem, nostack)) };
        crate::klog!(Debug, "smoke", "ESP before fault: {:#010x}", esp);
    }
    #[cfg(feature = "test-hooks")]
    if testhook::is(Hook::FaultUd) {
        crate::klog!(Debug, "smoke", "fault test: forcing #UD (no error code)");
        // SAFETY: a deliberate fault in a test-only build: `ud2` raises #UD, whose handler dumps
        // the frame and halts, so execution never continues past it.
        unsafe { core::arch::asm!("ud2", options(nomem, nostack)) };
    }
    #[cfg(feature = "test-hooks")]
    if testhook::is(Hook::FaultGp) {
        // Selector 0x38 lies one past the seven-entry GDT limit (0x37): #GP with the CPU-pushed
        // error code 0x38 — the EXC_STUB_ERR path. Segment registers can only be loaded from a
        // general-purpose register.
        crate::klog!(Debug, "smoke", "fault test: forcing #GP (error code path)");
        // SAFETY: a deliberate fault in a test-only build: loading the out-of-limit selector
        // raises #GP before DS changes, and its handler dumps the frame and halts, so execution
        // never continues past it.
        unsafe {
            core::arch::asm!(
                "mov ax, 0x38",
                "mov ds, ax",
                out("ax") _,
                options(nomem, nostack)
            );
        };
    }
}

/// The interrupt/timer diagnostic boot, once the interrupt core and the idle thread are up: report
/// the hardware state, wait for the live tick and the clock's deferred work, and audit the whole
/// subsystem.
#[cfg(target_arch = "x86")]
pub fn interrupts() {
    #[cfg(feature = "test-hooks")]
    if testhook::is(Hook::IrqSmoke) {
        crate::interrupt::smoke();
    }
}

/// The diagnostic boots once every subsystem is up, before the first process: the nonpaged pool's
/// growth past its old region, with directories made before and after it, then the kernel stack
/// region's.
#[cfg(target_arch = "x86")]
pub fn late() {
    #[cfg(feature = "test-hooks")]
    if testhook::is(Hook::PoolSmoke) {
        crate::mem::pool::smoke();
        crate::mem::kstacks::smoke();
    }
}

/// The device diagnostic boots, once the boot volume is mounted: the disk's (read the drive's
/// identity, the MBR, the volume boot sector, and the first file's sectors through the
/// interrupt-driven path), then the interrupt nesting's (a disk interrupt held behind the
/// keyboard's, both let in at once).
#[cfg(target_arch = "x86")]
pub fn devices() {
    #[cfg(feature = "test-hooks")]
    if testhook::is(Hook::DiskSmoke) {
        crate::hw::ide::smoke::run();
    }

    #[cfg(feature = "test-hooks")]
    if testhook::is(Hook::NestSmoke) {
        crate::interrupt::nest_smoke();
    }
}

/// The stop screen's test boots (in a build with the `test-hooks` feature), once every subsystem is
/// up and before the first program: the kernel option `stoptest=<kind>` stops the machine on
/// purpose, each kind through the path a real fault takes (`crate::bugcheck`), or holds it.
///
/// - `pagefault`: a read of a kernel address no table ever maps (the directory links' entries):
///   0x50 PAGE_FAULT_IN_NONPAGED_AREA.
/// - `doublefault`: a protection fault whose own gate lies past the descriptor table's limit, so
///   its delivery faults again: the processor raises a double fault, 0x7F with 8.
/// - `panic`: a kernel panic, 0x1E with STATUS_BREAKPOINT.
/// - `pfn`: the frame database audit's verdict path, handed a broken list (no hook in the database
///   corrupts it for real): 0x4E PFN_LIST_CORRUPT.
/// - `graphics`: the display's default graphics mode set, then a stop: the screen drawn on the
///   framebuffer.
/// - `hold`: the boot waits here for good, the boot console's screen left as it is (its tests read
///   it).
#[cfg(target_arch = "x86")]
pub fn stop_test() {
    #[cfg(feature = "test-hooks")]
    {
        use crate::boot::cmdline::{kernel_command_line, kernel_option_value};
        let Some(kind) = kernel_option_value(kernel_command_line(), b"stoptest") else {
            return;
        };
        let kind = core::str::from_utf8(kind).unwrap_or("?");
        crate::klog!(Debug, "smoke", "stop test: {kind}");
        match kind {
            "pagefault" => {
                let address = crate::mem::layout::DIRECTORY_LINKS.start;
                // SAFETY: a deliberate fault in a test-only build: the address is never mapped, so
                // the read raises #PF, whose handler stops the machine; nothing runs past it.
                unsafe {
                    core::arch::asm!("mov {0}, [{0}]", inout(reg) address => _, options(nostack));
                }
            }
            "doublefault" => {
                // No interrupt comes in between: the fault is the one the test raises.
                crate::pcr::pcr().mask_interrupts();
                let mut table = [0u16; 3];
                // SAFETY: `sidt` stores the descriptor table's limit and base into the 6 bytes
                // given, a local array; nothing else changes.
                unsafe {
                    core::arch::asm!("sidt [{}]", in(reg) table.as_mut_ptr(), options(nostack));
                }
                table[0] = 13 * 8 - 1;
                // SAFETY: a deliberate fault in a test-only build. `lidt` loads the table back
                // with the limit cut to the vectors below 13, so the #GP the out-of-limit selector
                // raises (see `cpu_faults`) cannot be delivered: the processor raises #DF instead,
                // whose gate (8) is inside the limit, and its handler stops the machine; nothing
                // runs past it.
                unsafe {
                    core::arch::asm!(
                        "lidt [{}]",
                        "mov ax, 0x38",
                        "mov ds, ax",
                        in(reg) table.as_ptr(),
                        out("ax") _,
                        options(nostack)
                    );
                }
            }
            "panic" => panic!("stop test: a deliberate panic"),
            "pfn" => {
                use crate::mem::frame::{AuditError, FrameState};
                let state = FrameState::Free;
                crate::bugcheck::frames_hold(Err(AuditError::TotalMismatch { state }));
            }
            "graphics" => {
                let request = crate::hw::vbe::ModeRequest::default();
                if let Err(error) = crate::hw::vbe::enter_graphics_mode(&request) {
                    panic!("stop test: no graphics mode ({error:?})");
                }
                use crate::bugcheck::{bugcheck, KMODE_EXCEPTION_NOT_HANDLED, STATUS_BREAKPOINT};
                bugcheck(KMODE_EXCEPTION_NOT_HANDLED, STATUS_BREAKPOINT, 0, 0, 0);
            }
            "hold" => loop {
                crate::pcr::pcr().mask_interrupts();
                crate::pcr::pcr().unmask_and_halt();
            },
            _ => panic!("stoptest={kind}: no such stop test"),
        }
    }
}
