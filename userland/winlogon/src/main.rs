//! winlogon.exe, the logon subsystem's process: a native image (ntdll alone, on the native
//! runtime), started at its entry point with the PEB as its argument, as Windows 2000 starts a
//! native program. At its start it announces its command line on the debugger's channel, then
//! serves its LPC port, the one the session manager sends the Initial Command through: it takes the
//! connection, receives the request and reports it, then waits for ever, as the session manager's
//! start ends by waiting on the subsystems it started.
//!
//! It is a stand-in: the logon subsystem's real work (the GINA, the logon prompt, running the
//! Initial Command itself) is a later milestone. What the boot needs of it here is a real process
//! the session manager can start, register and wait on, and the port the Initial Command goes
//! through — so the command runs in the started session, not as a direct child of smss.

#![no_std]
#![no_main]

use native::port::{self, PortRequest};
use native::{debug, Startup, Status, WideBuf, STATUS_NAME_TOO_LONG};

native::entry!(main);

/// winlogon's LPC port's name: where the session manager connects and sends the Initial Command.
const PORT: &str = "\\BaseNamedObjects\\f2k-winlogon";

/// The longest delay one NtDelayExecution asks for, in milliseconds; the wait repeats it.
const FOREVER: u32 = u32::MAX;

fn main(startup: &mut Startup) -> Status {
    debug!("{}", winlogon::announcement(startup.command_line()));
    // The port served below never returns; a port that cannot be made is reported and the wait
    // still holds, so the session manager's wait on this process is never left early.
    if let Err(status) = serve() {
        debug!("winlogon: port not served ({:#010x})\n", status);
    }
    loop {
        native::delay(FOREVER);
    }
}

/// Serve winlogon's port: take the session manager's connection, then each request on it, and
/// report the Initial Command's (see the module notes).
///
/// The port is made with no security descriptor, so any process can connect to it today; the
/// session manager at least requires the port's server to be LocalSystem's (S-1-5-18) on its
/// connect. A security descriptor on the port itself — and a check of the client, not only the
/// server — is required once the port does real work (the logon flow, milestone 11); until then
/// the port only answers a debug print.
fn serve() -> Result<(), Status> {
    let name = WideBuf::<64>::of(PORT).map_err(|_| STATUS_NAME_TOO_LONG)?;
    let connection = port::create_port(&PortRequest {
        name: Some(name.units()),
        waitable: false,
        max_connection_info: 256,
        max_message: 256,
    })?;
    loop {
        let request = port::listen(&connection)?;
        let Some(server) = port::accept(&request, 0, true)? else {
            continue;
        };
        // The accepted client wakes on the server communication port's completion.
        port::complete(&server)?;
        if let Some(received) = port::receive(&server, None)? {
            debug!("{}", winlogon::initial_command(received.message.data()));
        }
    }
}
