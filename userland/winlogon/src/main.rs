//! winlogon.exe, the logon subsystem's process: a Win32 GUI-subsystem image — mapped with the
//! shipped DLLs (ntdll, kernel32, user32, gdi32, advapi32; src/dlls.rs), started through kernel32's
//! start thunk, which calls the entry point below — that the session manager starts as a Win32
//! process in session 0, on the window station WinSta0 the boot's win32k gives every process. At
//! its start it announces its command line on the debugger's channel, then serves its LPC port, the
//! one the session manager sends the Initial Command through: it takes the connection, receives
//! the request and reports it, then waits for ever, as the session manager's start ends by waiting
//! on the subsystems it started.
//!
//! It is a stand-in: the logon subsystem's real work (the GINA, the logon prompt, running the
//! Initial Command itself) is a later milestone. What the boot needs of it here is a real Win32
//! process the session manager can start, register and wait on, and the port the Initial Command
//! goes through — so the command runs in the started session, not as a direct child of smss.

#![no_std]
#![no_main]

mod dlls;

use native::port::{self, PortRequest};
use native::{debug, Status, WideBuf, STATUS_NAME_TOO_LONG};

#[link(
    name = "kernel32",
    kind = "raw-dylib",
    import_name_type = "undecorated"
)]
unsafe extern "system" {
    fn GetCommandLineW() -> *const u16;
}

/// The program's entry point, the one the build names (build.rs): a Win32 image's main thread
/// starts at kernel32's start thunk, which calls this cdecl function — never returning — and ends
/// the process with what it returns.
#[unsafe(no_mangle)]
extern "C" fn f2k_start() -> ! {
    native::terminate_process(main())
}

/// winlogon's LPC port's name: where the session manager connects and sends the Initial Command.
const PORT: &str = "\\BaseNamedObjects\\f2k-winlogon";

/// The longest delay one NtDelayExecution asks for, in milliseconds; the wait repeats it.
const FOREVER: u32 = u32::MAX;

fn main() -> u32 {
    // The shipped DLLs are mapped with the image through its import table (src/dlls.rs); the
    // black box keeps the entry-point references the table's entries come from.
    core::hint::black_box(dlls::mapped());
    debug!("{}", winlogon::announcement(command_line()));
    // The port served below never returns; a port that cannot be made is reported and the wait
    // still holds, so the session manager's wait on this process is never left early.
    if let Err(status) = serve() {
        debug!("winlogon: port not served ({:#010x})\n", status);
    }
    loop {
        native::delay(FOREVER);
    }
}

/// The command line, as a Win32 program reads it (GetCommandLineW), up to its NUL: the units live
/// in the process parameters, for as long as the process.
fn command_line() -> &'static [u16] {
    // SAFETY: no arguments.
    let at = unsafe { GetCommandLineW() };
    if at.is_null() {
        return &[];
    }
    let mut length = 0;
    // SAFETY: the command line is NUL-terminated.
    while unsafe { at.wrapping_add(length).read() } != 0 {
        length += 1;
    }
    // SAFETY: the `length` units before the NUL, in the process parameters.
    unsafe { core::slice::from_raw_parts(at, length) }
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
