//! F2K kernel library.
//!
//! Built two ways: as the `ntoskrnl` binary, the image the boot loader enters at its `_start`, and
//! as a host test harness where the x86-only assembly is cfg'd out and the pure-Rust parts get unit
//! tests (`make run-tests`). The host's plain library build exists for the documentation tests:
//! the compile-fail examples of the level tokens and the locks, which `make run-tests` runs too.

#![cfg_attr(not(test), no_std)]
// Host builds exist only to run unit tests.
#![cfg_attr(not(target_arch = "x86"), allow(dead_code))]
// The host's plain library build compiles the test-only paths' callees without the tests: what is
// unused there is not the target's concern.
#![cfg_attr(all(not(test), not(target_arch = "x86")), allow(unused))]

// The host's plain library build (the documentation tests' dependency) has std, as the unit tests
// do: the host's processor control region is a thread-local.
#[cfg(all(not(test), not(target_arch = "x86")))]
extern crate std;

// The kernel's log: klog!, and the debug port's sink (the debugport feature)
mod log;

// The stop screen: KeBugCheckEx, the one way the kernel stops on an error it cannot recover from
mod bugcheck;

// The boot console: the text screen the boot's screen-class lines show on, until the first program
// takes it
mod bootcon;

// Boot module (the image's entry point and the boot's phases)
mod boot;

// The CPU tables: GDT (segments, TEB, TSS) and IDT (exceptions, the syscall gate, the
// hardware-vector stubs)
mod cpu;

// The hardware layer: the system hardware behind the hardware abstraction layer (port I/O, the
// interrupt controller pair, the interval timer, the real-time clock, the VBE framebuffer) and the
// device drivers (the IDE disk, the i8042's keyboard and mouse, the serial port, the VGA text
// screen)
mod hw;

// The input class drivers: the funnels from the input port drivers to win32k (mouclass)
mod input;

// The hardware abstraction layer: the one interface the kernel reaches the platform's system
// hardware through (the port space, the interrupt controller, the interval timer, the real-time
// clock, the display's mode)
mod hal;

// The interrupt core: interrupt objects, the vector table, the level discipline, the deferred
// procedure call queue, and the interval clock
mod interrupt;

// Level tokens: the interrupt level as a type, and the state each level owns. Public on the host,
// where the documentation tests name it from outside the crate.
#[cfg(target_arch = "x86")]
mod level;
#[cfg(not(target_arch = "x86"))]
pub mod level;

// The processor control region: the level ledger, the deferred procedure call queue and the
// processor's threads
mod pcr;

// The processors the boot started: KeNumberProcessors and the active set, the one source every
// processor-count answer reads
mod processors;

// Memory management: physical frame allocator
mod mem;

// State outside the level cells: set-once values, static buffers handed out once, and the short
// lock for passive-level state. Public on the host, as the level tokens are.
#[cfg(target_arch = "x86")]
mod sync;
#[cfg(not(target_arch = "x86"))]
pub mod sync;

// Executable loading: PE32 parsing, and the kernel-side loader (staging, section mapping, entry
// into ring 3)
mod exec;

// Ring 3: user-mode entry, the syscall gate and its argument types, the user-mode heap, process end
mod user;

// The NT system services: Windows 2000's Nt* calls, by Windows 2000's numbers, over the object
// manager
mod nt;

// win32k: window stations and desktops, and the second service table (user32's own NtUser* calls,
// by Windows 2000's numbers from 0x1000)
mod win32k;

// The console server: the kernel's stand-in for csrss, which kernel32's console calls reach through
// ntdll's CsrClientCallServer
mod csr;

// The session's end: ExitWindowsEx's work, carried out by the console server's control thread
mod session;

// The debugger's print channel: ntdll's DbgPrint, written to COM1
mod dbgprint;

// The process object and the suite runner: per-process directory, gate stack, user heap
mod process;

// NT status codes: the documented values the kernel's internal APIs report
mod status;

// Block devices: the description and read contract every storage device implements, partition
// views, and the device registry
mod block;

// The device tree and the I/O manager: the nodes the buses report, and the legacy drivers, their
// devices and the requests sent down to them
mod dev;

// The .sys loader, re-exported for the driver crates' host tests, which read an emitted driver
// image through it end to end (drivers/fat32sys's). Host only: on the target the kernel links
// its own loaders, and the rest of dev stays crate-private.
#[cfg(not(target_arch = "x86"))]
pub use dev::loader::{load_staged, ImportName, LoadError, Snap, StagedModule};

// File systems: the FAT32 volume over a block device
mod fs;

// The scheduler: thread objects, priority bands, ready queues, the quantum, the dispatcher's state
// machines
mod sched;

// The object manager: the typed object pools, object ids, pointer and handle counts, names
mod ob;

// The local procedure call: ports, their messages and queues, and the threads waiting on them
mod lpc;

// Slot pools: growable, generation-checked tables of records named by an index, an id or a handle
mod slots;

// The global atom table: the window station's atoms, which the atom services add, find, delete
// and query
mod atom;

// The configuration manager: the registry's keys and values, in kernel memory
mod cm;

// The security reference monitor's stand-in: the process's token and the privileges it lists,
// bookkeeping only (nothing checks them)
mod se;

// The security reference monitor: SIDs, ACLs, security descriptors, privileges, the access check
mod sec;

// The SID primitives: the byte layout, the well-known SIDs, and the operations on the bytes

// The access control lists: the ACL and ACE layouts, and the editors over them in a byte buffer

// Security descriptors: the SECURITY_DESCRIPTOR header in absolute and self-relative form,
// its accessors, packing/unpacking, and capture from another address space through a seam.
// Nothing calls it yet (the object-manager wiring lands later), so the unused-item lint is
// allowed for now.

// Wall-clock time and the performance counter: the boot's real-time clock reading, the FILETIME
// the system services and the shared data page report
mod time;

// The opt-in performance trace (the perf-trace feature): the clock interrupt's sampler and the
// COM1 dump the harness turns into a profiler.firefox.com profile
#[cfg(feature = "perf-trace")]
mod perf;

// ntoskrnl.exe's exports: the bodies kernel/exports.toml implements, kept in the link
mod exports;

#[cfg(target_arch = "x86")]
use core::arch::asm;

/// Print the panic message on the debug port and stop: KMODE_EXCEPTION_NOT_HANDLED with a
/// breakpoint's status, as a free build of Windows 2000 stops on an assertion with no debugger
/// attached (see [`bugcheck`]), the message on the screen.
///
/// The `#[panic_handler]` must be defined exactly once, in the final binary (a library must not
/// define one); the binary's handler forwards here so both crates share this one code path.
#[cfg(all(not(test), target_arch = "x86"))]
pub fn panic(info: &core::panic::PanicInfo) -> ! {
    use bugcheck::STATUS_BREAKPOINT;
    stop!(
        KMODE_EXCEPTION_NOT_HANDLED,
        [STATUS_BREAKPOINT, 0, 0, 0],
        "cpu",
        raw,
        "KERNEL PANIC: {}",
        info
    )
}

/// Halt the CPU with interrupts disabled: the terminal state of a kernel that cannot continue
/// (panic, unhandled fault). Ticks do not resume here.
#[cfg(target_arch = "x86")]
pub(crate) fn halt() -> ! {
    loop {
        // SAFETY: ring 0, where `cli` and `hlt` are permitted; they touch no memory and no stack,
        // and the loop halts again if a non-maskable interrupt wakes the CPU.
        unsafe {
            asm!("cli", "hlt", options(nomem, nostack));
        }
    }
}

/// Kernel entry point
///
/// Called by `_start` (boot/mod.rs) with the values the Multiboot loader left in EAX and EBX,
/// which the boot loader hands on as it found them. The boot's subsystems start from the subsystem
/// table, in its dependency order, phase by phase ([`boot::subsys`]), each diagnostic boot at its
/// phase's end, then the boot context becomes the idle thread under the first user process.
#[cfg(target_arch = "x86")]
#[no_mangle]
pub extern "C" fn kmain(magic: u32, multiboot_info: u32) -> ! {
    // Phase 0 (the processor, memory, the executive's tables), then Phase 1 (interrupts and the
    // scheduler, the devices, what reads the boot volume, the system DLLs).
    boot::start_subsystems(magic, multiboot_info);

    // The user processes (the programs the kernel command line lists, else exit0, through the PE
    // loader, one after another; a fault-test hook substitutes its own), each entered as
    // its main thread: this boot context becomes the idle thread. An image ends through its exit
    // import, which reports the exit code on COM1; the idle thread then tears the process down
    // and starts the next, or rests.
    user::run_user_process()
}
