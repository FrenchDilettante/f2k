//! The test hooks: the diagnostic boots the on-target suite runs
//! (tests/core/kernel/test_kernel.py's fault and smoke cases, tests/core/test_input.py,
//! test_mouse.py, test_apic.py), compiled into the test kernels alone (the `test-hooks` feature,
//! which the Makefile's TEST_HOOKS turns on for every profile but release, and the suite for each
//! of its builds) and each inert unless the kernel option `testhook=<name>` names it. One test
//! kernel serves every diagnostic boot: the suite builds no kernel per diagnostic. A boot names one
//! hook at most; a name no hook has stops the boot (a misspelt hook would otherwise pass for a
//! plain boot). The stop screen's boots have their own option, `stoptest=<kind>`
//! (`super::diagnostics::stop_test`), in the same builds.

/// A diagnostic boot (each one's name, the option's value, in [`Hook::NAMES`]).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hook {
    /// `fault-test-ud`: #UD once the CPU tables and the memory are up
    /// (`super::diagnostics::cpu_faults`).
    FaultUd,
    /// `fault-test-gp`: #GP with an error code, likewise.
    FaultGp,
    /// `fault-test-badargs`: the ring-3 stub passes an unmapped user address as the syscall
    /// argument pointer, so a fault inside the kernel's argument copy ends the process
    /// (`crate::user::BADARGS_STUB`).
    FaultBadargs,
    /// `fault-test-segments`: the stub loads the TEB's selector into DS/ES, spins across several
    /// clock ticks, then exits through the syscall gate: the kernel's entry stubs must not run on
    /// the user's data segments.
    FaultSegments,
    /// `fault-test-threadexit`: the stub raises NtTerminateThread on the main thread of a boot
    /// without user threads, then exits with the service's status.
    FaultThreadexit,
    /// `fault-test-exitio`: the stub ends its process while a second thread is inside a disk read,
    /// then the volume is checked usable after the teardown.
    FaultExitio,
    /// `fault-test-ntclose`: the stub raises NtClose by Windows 2000's service number (0x18) on a
    /// handle naming nothing: the NT service table must answer STATUS_INVALID_HANDLE.
    FaultNtclose,
    /// `irq-smoke`: the PIC remap and masks, the PIT's programming, the tick, the clock DPC and
    /// the interrupt audit, reported once the interrupts are up.
    IrqSmoke,
    /// `disk-smoke`: the IDE drive's identity, the MBR, the volume boot sector and the first
    /// fixture's sector, read through the IRQ14 path once the devices are up.
    DiskSmoke,
    /// `kbd-smoke`: each byte the keyboard driver takes and each record the console appends.
    KbdSmoke,
    /// `apic-smoke`: the local APIC and the I/O APICs the MADT names, read once ACPI is.
    ApicSmoke,
    /// `mouse-smoke`: each packet the i8042 mouse assembles and each record the class driver
    /// takes.
    MouseSmoke,
    /// `nest-smoke`: the disk's interrupt held behind the keyboard's in service.
    NestSmoke,
    /// `pool-smoke`: the nonpaged pool's and the kernel stack region's growth, before the first
    /// process.
    PoolSmoke,
    /// `callback-smoke`: the user-mode callbacks from winsta's first win32k service.
    CallbackSmoke,
}

impl Hook {
    /// Every hook with its name, the value `testhook=` takes (the cargo feature each was before).
    pub const NAMES: [(Hook, &'static [u8]); 15] = [
        (Hook::FaultUd, b"fault-test-ud"),
        (Hook::FaultGp, b"fault-test-gp"),
        (Hook::FaultBadargs, b"fault-test-badargs"),
        (Hook::FaultSegments, b"fault-test-segments"),
        (Hook::FaultThreadexit, b"fault-test-threadexit"),
        (Hook::FaultExitio, b"fault-test-exitio"),
        (Hook::FaultNtclose, b"fault-test-ntclose"),
        (Hook::IrqSmoke, b"irq-smoke"),
        (Hook::DiskSmoke, b"disk-smoke"),
        (Hook::KbdSmoke, b"kbd-smoke"),
        (Hook::ApicSmoke, b"apic-smoke"),
        (Hook::MouseSmoke, b"mouse-smoke"),
        (Hook::NestSmoke, b"nest-smoke"),
        (Hook::PoolSmoke, b"pool-smoke"),
        (Hook::CallbackSmoke, b"callback-smoke"),
    ];

    /// The hook `name` names, if any.
    pub fn named(name: &[u8]) -> Option<Hook> {
        Self::NAMES
            .iter()
            .find(|(_, each)| *each == name)
            .map(|&(hook, _)| hook)
    }
}

/// The hook a kernel command line arms: its `testhook=` option's. Err with the value when it names
/// no hook.
pub fn parse(kernel: &[u8]) -> Result<Option<Hook>, &[u8]> {
    match super::cmdline::kernel_option_value(kernel, b"testhook") {
        None => Ok(None),
        Some(name) => Hook::named(name).map(Some).ok_or(name),
    }
}

/// The armed hook, read off the command line at the first ask after its capture: [`UNREAD`]
/// until then, [`NONE`] for a boot without one, else the hook's index in [`Hook::NAMES`].
#[cfg(target_arch = "x86")]
static ARMED: core::sync::atomic::AtomicU8 = core::sync::atomic::AtomicU8::new(UNREAD);
#[cfg(target_arch = "x86")]
const UNREAD: u8 = u8::MAX;
#[cfg(target_arch = "x86")]
const NONE: u8 = u8::MAX - 1;

/// The hook this boot's command line arms, None when it names none (or is not captured yet).
///
/// # Panics
///
/// `testhook=` names no hook: the boot stops rather than run as a plain one.
#[cfg(target_arch = "x86")]
pub fn armed() -> Option<Hook> {
    use core::sync::atomic::Ordering;
    let mut index = ARMED.load(Ordering::Relaxed);
    if index == UNREAD {
        if !super::cmdline::captured() {
            return None;
        }
        let hook = parse(super::cmdline::kernel_command_line()).unwrap_or_else(|name| {
            panic!(
                "testhook=: no test hook is named {:?}",
                core::str::from_utf8(name).unwrap_or("(not UTF-8)")
            )
        });
        index = hook.map_or(NONE, |hook| {
            Hook::NAMES
                .iter()
                .position(|&(each, _)| each == hook)
                .unwrap_or(0) as u8
        });
        // Every reader computes the same value from the same line: a race stores it twice.
        ARMED.store(index, Ordering::Relaxed);
    }
    Hook::NAMES.get(index as usize).map(|&(hook, _)| hook)
}

/// Whether this boot's command line arms `hook`.
#[cfg(target_arch = "x86")]
pub fn is(hook: Hook) -> bool {
    armed() == Some(hook)
}

#[cfg(test)]
mod tests {
    use super::{parse, Hook};

    /// Each hook answers to its own name, and the names are distinct.
    #[test]
    fn every_hook_is_named_once() {
        for &(hook, name) in &Hook::NAMES {
            assert_eq!(Hook::named(name), Some(hook));
        }
        assert_eq!(Hook::named(b"run-ret0"), None);
    }

    /// The option stands before the user command line's separator, as every kernel option does;
    /// without it no hook is armed, and a name no hook has is refused with the name.
    #[test]
    fn the_option_arms_the_hook_it_names() {
        assert_eq!(
            parse(b"hal=standard testhook=irq-smoke"),
            Ok(Some(Hook::IrqSmoke))
        );
        assert_eq!(
            parse(b"testhook=pool-smoke -- hello.exe"),
            Ok(Some(Hook::PoolSmoke))
        );
        assert_eq!(parse(b"sos -- prog.exe testhook=pool-smoke"), Ok(None));
        assert_eq!(parse(b""), Ok(None));
        assert_eq!(parse(b"testhook=irq"), Err(&b"irq"[..]));
    }
}
