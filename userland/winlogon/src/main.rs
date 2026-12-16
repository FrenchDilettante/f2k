//! winlogon.exe, the logon subsystem's process: a native image (ntdll alone, on the native
//! runtime), started at its entry point with the PEB as its argument, as Windows 2000 starts a
//! native program. At its start it announces its command line on the debugger's channel, then waits
//! for ever, as the session manager's start ends by waiting on the subsystems it started.
//!
//! It is a stand-in: the logon subsystem's real work (the GINA, the logon prompt) is a later
//! milestone. What the boot needs of it here is only a real process the session manager can start,
//! register and wait on.

#![no_std]
#![no_main]

use native::{debug, Startup, Status};

native::entry!(main);

/// The longest delay one NtDelayExecution asks for, in milliseconds; the wait repeats it.
const FOREVER: u32 = u32::MAX;

fn main(startup: &mut Startup) -> Status {
    debug!("{}", winlogon::announcement(startup.command_line()));
    loop {
        native::delay(FOREVER);
    }
}
