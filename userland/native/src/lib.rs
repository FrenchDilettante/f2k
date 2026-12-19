//! The runtime of F2K's native programs: programs linked against ntdll alone
//! (`/SUBSYSTEM:NATIVE`), as Windows 2000's smss.exe and autochk.exe are, which run before any
//! subsystem exists. smss is the first (smss.md); the native test programs use it too.
//!
//! A program is a crate of its own whose binary names its `main` with [`entry!`] and builds with
//! build-support/native.rs's `build_native`. This crate gives it:
//! - the entry point the linker names, NtProcessStartup, which Windows 2000 starts a native program
//!   at with the PEB as its argument: the program's `main` runs with its [`Startup`] (the image
//!   path, the command line and the environment from the PEB's process parameters), then the
//!   process ends with the status it returns;
//! - a panic handler: the panic's message on the debugger's channel, then the process ends with
//!   STATUS_UNSUCCESSFUL ([`PANIC_STATUS`]);
//! - the debugger's channel, DbgPrint ([`debug!`]): a native program has no console;
//! - the calls a native program makes first, wrapped safely (src/sys.rs): handles that close
//!   themselves, a process made with RtlCreateUserProcess — its standard handles its creator's own
//!   (src/create.rs) — and its first thread resumed, a thread of its own with RtlCreateUserThread,
//!   waits, delays, exit statuses, the process's and a thread's end, the subsystem registration of
//!   a process it started ([`register_subsystem`]) and the machine's stop for a failed required
//!   subsystem ([`stop_subsystem`]);
//! - the calls smss's configuration makes: object directories and symbolic links (src/object.rs),
//!   registry keys and values and NtInitializeRegistry (src/registry.rs, its answers' parsing
//!   host-tested), files renamed and deleted (src/file.rs), image sections made and views read
//!   (src/section.rs), a privilege, the processors' information and the process's own environment
//!   (src/system.rs);
//! - LPC ports: one made, a datagram sent, the next message received (src/port.rs);
//! - the process's own token looked at: its user and a privilege's state (src/token.rs, its
//!   answers' parsing host-tested);
//! - UTF-16 text without an allocator (src/text.rs: a string of fixed room, units shown as text, a
//!   debugger line, an environment block's variables), host-tested.
//!
//! `unsafe` lives in the calls' modules (ntdll's imports) and src/startup.rs (the PEB's reads); the
//! programs are safe Rust.

#![cfg_attr(not(test), no_std)]

// What the compiler expects of an MSVC environment without its C runtime.
extern crate compiler_helpers as _;

#[cfg(any(test, all(target_arch = "x86", target_os = "windows")))]
mod create;
#[cfg(all(target_arch = "x86", target_os = "windows"))]
pub mod file;
#[cfg(all(target_arch = "x86", target_os = "windows"))]
pub mod object;
#[cfg(all(target_arch = "x86", target_os = "windows"))]
pub mod port;
pub mod registry;
#[cfg(all(target_arch = "x86", target_os = "windows"))]
pub mod section;
#[cfg(all(target_arch = "x86", target_os = "windows"))]
mod startup;
#[cfg(all(target_arch = "x86", target_os = "windows"))]
mod sys;
#[cfg(all(target_arch = "x86", target_os = "windows"))]
pub mod system;
mod text;
pub mod token;

#[cfg(all(target_arch = "x86", target_os = "windows"))]
pub use startup::{start, Startup};
#[cfg(all(target_arch = "x86", target_os = "windows"))]
pub use sys::{
    apply_logon_token,
    create_process,
    create_thread,
    current_client_id,
    delay,
    exit_thread,
    open_process,
    parent_process_id,
    print,
    process_creation_time,
    register_subsystem,
    stop_subsystem,
    terminate_process,
    wait,
    ClientId,
    Handle,
    ImageInformation,
    Process,
    Status,
    Thread,
    Wait,
    OBJ_CASE_INSENSITIVE,
    STATUS_NAME_TOO_LONG,
    STATUS_PENDING,
    STATUS_SUCCESS,
    STATUS_TIMEOUT,
};
pub use text::{units_of, variable, Full, Line, Wide, WideBuf};

/// The status a panic ends the process with: STATUS_UNSUCCESSFUL.
pub const PANIC_STATUS: u32 = 0xC000_0001;

/// The program's entry point: `entry!(main)` in its binary's root defines NtProcessStartup, the
/// function build-support/native.rs's /ENTRY names, which runs `main` (`fn(&mut Startup) ->
/// Status`)
/// and ends the process with the status it returns.
#[macro_export]
macro_rules! entry {
    ($main:path) => {
        /// The image's entry point (the runtime's: `native::entry!`), its argument the PEB.
        #[unsafe(no_mangle)]
        extern "C" fn NtProcessStartup(peb: u32) -> ! {
            // SAFETY: the system starts a native image here with its PEB as the argument.
            unsafe { $crate::start(peb, $main) }
        }
    };
}

/// A line to the debugger's channel (DbgPrint), formatted as `format!` formats: `debug!("x: {}\n",
/// x)`. Cut at DbgPrint's 511 bytes.
#[macro_export]
macro_rules! debug {
    ($($argument:tt)*) => {
        $crate::print(format_args!($($argument)*))
    };
}

/// A panic ends the program: its message on the debugger's channel, then [`PANIC_STATUS`].
#[cfg(all(target_arch = "x86", target_os = "windows", not(test)))]
#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    print(format_args!("{info}\n"));
    terminate_process(PANIC_STATUS)
}
