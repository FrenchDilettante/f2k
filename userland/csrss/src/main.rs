//! csrss.exe, the console subsystem's process: a native image (ntdll alone, on the native runtime),
//! started at its entry point with the PEB as its argument, as Windows 2000 starts a native
//! program. At its start it announces its command line on the debugger's channel, then waits for
//! ever, as the session manager's start ends by waiting on the subsystems it started.
//!
//! It serves no LPC port and sets no hard-error port: F2K's console calls keep being served by
//! the kernel's own stand-in (kernel/src/csr), and this image is only a real process the session
//! manager can start and wait on.

#![no_std]
#![no_main]

use native::{debug, Startup, Status};

native::entry!(main);

/// The longest delay one NtDelayExecution asks for, in milliseconds; the wait repeats it.
const FOREVER: u32 = u32::MAX;

fn main(startup: &mut Startup) -> Status {
    debug!("{}", csrss::announcement(startup.command_line()));
    loop {
        native::delay(FOREVER);
    }
}
