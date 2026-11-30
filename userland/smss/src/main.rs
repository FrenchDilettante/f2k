//! smss.exe, the session manager: the first user-mode process, which the kernel starts at the end
//! of its initialisation (with the kernel option `smss`: `kernel/src/process/smss.rs`), as Windows
//! 2000's phase 1 starts `\SystemRoot\System32\smss.exe`. A native program (ntdll alone, on the
//! native runtime).
//!
//! The skeleton (smss.md slice K1): it reports its command line on the debugger's channel, then
//! waits for ever, as Windows 2000's smss ends its start by waiting on the subsystems it started.
//! It never ends: the kernel stops the machine when it does (SESSION5_INITIALIZATION_FAILED). The
//! later slices fill in the session manager's steps (smss.md §2.2) before the wait.

#![no_std]
#![no_main]

use native::{debug, Startup, Status, Wide};

native::entry!(main);

/// The longest delay one NtDelayExecution asks for, in milliseconds; the wait repeats it.
const FOREVER: u32 = u32::MAX;

fn main(startup: &Startup) -> Status {
    debug!("smss: command line: {}\n", Wide(startup.command_line()));
    loop {
        native::delay(FOREVER);
    }
}
