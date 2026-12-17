//! winlogon.exe, the logon subsystem's process: a Win32 GUI-subsystem image — mapped with the
//! shipped DLLs (ntdll, kernel32, user32, gdi32, advapi32; src/dlls.rs), started through kernel32's
//! start thunk, which calls the entry point below — that the session manager starts as a Win32
//! process in session 0, on the window station WinSta0 the boot's win32k gives every process. At
//! its start it announces its command line on the debugger's channel, then loads and drives the
//! GINA the registry's Winlogon key names (the seeded GinaDll): it reads the value through
//! advapi32 (the default `msgina.dll` when absent), LoadLibraryW's the DLL, resolves the Wlx*
//! exports by name, runs WlxNegotiate and WlxInitialize with its dispatch table, and makes the one
//! logon attempt, which the stub answers with the auto-logon — all reported on the debug channel.
//! It then serves its LPC port, the one the session manager sends the Initial Command through: it
//! takes the connection, receives the request and reports it, then waits for ever, as the session
//! manager's start ends by waiting on the subsystems it started.
//!
//! When the GINA answers the logon attempt with the logon, the logon flow applies the session's
//! logon token: winlogon gives its own process — the session's process — the token the kernel
//! makes from the interactive logon (the SYS_LOGON_TOKEN service), which records the logon, and
//! reports the applied token's contents read back through the token itself (its user, its groups,
//! its logon session's id). The application waits until the Initial Command has arrived on the
//! port: the session manager requires the port's server to be LocalSystem's at its connect, so the
//! token is applied only once the session is up. The port also carries the SAS: the kernel routes a
//! Ctrl+Alt+Del chord recognized in the console's key-event stream to it as a datagram, and
//! winlogon takes it to the GINA's WlxLoggedOnSAS when the logon was applied — the ruled response
//! before it (see [`sas`]). The shell start is later work; what the boot needs of winlogon here is
//! the GINA driven once over the Wlx* seam, the logon applied, and the port the Initial Command
//! goes through — so the command runs in the started session, not as a direct child of smss.

#![no_std]
#![no_main]

mod dlls;

use core::ffi::CStr;

use native::port::{self, PortRequest};
use native::{debug, Status, WideBuf, STATUS_NAME_TOO_LONG};
use winlogon::{gina, sas};

#[link(
    name = "kernel32",
    kind = "raw-dylib",
    import_name_type = "undecorated"
)]
unsafe extern "system" {
    fn GetCommandLineW() -> *const u16;
    fn LoadLibraryW(name: *const u16) -> u32;
    fn GetProcAddress(module: u32, name: *const u8) -> u32;
}

#[link(
    name = "advapi32",
    kind = "raw-dylib",
    import_name_type = "undecorated"
)]
unsafe extern "system" {
    fn RegOpenKeyExW(
        key: u32,
        sub_key: *const u16,
        options: u32,
        access: u32,
        result: *mut u32,
    ) -> u32;
    fn RegQueryValueExW(
        key: u32,
        name: *const u16,
        reserved: *mut u32,
        kind: *mut u32,
        data: *mut u8,
        size: *mut u32,
    ) -> u32;
    fn RegCloseKey(key: u32) -> i32;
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

/// WlxNegotiate's signature: BOOL (DWORD dwWinlogonVersion, PDWORD pdwDllVersion).
type WlxNegotiate = unsafe extern "system" fn(u32, *mut u32) -> u32;

/// WlxInitialize's signature: BOOL (LPWSTR lpWinsta, HANDLE hWlx, PVOID, PVOID pWinlogonFunctions,
/// PVOID* pWlxContext).
type WlxInitialize =
    unsafe extern "system" fn(*const u16, u32, *mut u8, *mut u8, *mut *mut u8) -> u32;

/// WlxLoggedOutSAS's signature: int (PVOID, DWORD dwSasType, PLUID, PSID, PDWORD pdwOptions,
/// PHANDLE phToken, PWLX_MPR_NOTIFY_INFO, PVOID* pProfile).
type WlxLoggedOutSas = unsafe extern "system" fn(
    *mut u8,
    u32,
    *mut u8,
    *mut u8,
    *mut u32,
    *mut u32,
    *mut u8,
    *mut *mut u8,
) -> i32;

/// WlxLoggedOnSAS's signature: int (PVOID, DWORD dwSasType, PVOID pReserved).
type WlxLoggedOnSas = unsafe extern "system" fn(*mut u8, u32, *mut u8) -> i32;

/// The GINA winlogon loaded and initialized: the context its WlxInitialize handed back and its
/// SAS entry points — the logon attempt's and the logged-on SAS's.
struct Gina {
    context: *mut u8,
    logged_out_sas: WlxLoggedOutSas,
    logged_on_sas: WlxLoggedOnSas,
}

fn main() -> u32 {
    // The shipped DLLs are mapped with the image through its import table (src/dlls.rs); the
    // black box keeps the entry-point references the table's entries come from.
    core::hint::black_box(dlls::mapped());
    debug!("{}", winlogon::announcement(command_line()));
    // The GINA: load it from the registry's GinaDll, negotiate and initialize it, then make the
    // one logon attempt — the stub answers it with the auto-logon.
    let gina = load_gina();
    let mut logon = false;
    if let Some(loaded) = &gina {
        // SAFETY: the GINA's export, the interface's signature; the stub reads none of the
        // out parameters.
        let action = unsafe {
            (loaded.logged_out_sas)(
                loaded.context,
                0,
                core::ptr::null_mut(),
                core::ptr::null_mut(),
                core::ptr::null_mut(),
                core::ptr::null_mut(),
                core::ptr::null_mut(),
                core::ptr::null_mut(),
            )
        };
        debug!("{}", gina::logged_out_sas(action));
        logon = gina::applies_logon(action);
    }
    // The port served below never returns; a port that cannot be made is reported and the wait
    // still holds, so the session manager's wait on this process is never left early.
    if let Err(status) = serve(logon, gina) {
        debug!("winlogon: port not served ({:#010x})\n", status);
    }
    loop {
        native::delay(FOREVER);
    }
}

/// Apply the session's logon token, the logon flow's step after the GINA's logon answer: give this
/// process the token the kernel makes from the interactive logon (the logon application, which
/// records the logon), then report the applied token's contents as they read back through the
/// token itself — its user, its groups and its logon session's id. A refusal is reported and
/// changes nothing.
fn apply_logon() {
    let Ok(client) = native::current_client_id() else {
        return;
    };
    let status = match native::apply_logon_token(client.process) {
        Ok(()) => 0,
        Err(status) => status,
    };
    debug!("{}", winlogon::logon_applied(status));
    if status != 0 {
        return;
    }
    let Ok(token) = native::token::open_process_token() else {
        return;
    };
    let mut answer = [0u8; winlogon::ANSWER_ROOM];
    if let Ok(read) = native::token::query(&token, winlogon::TOKEN_USER, &mut answer) {
        if let Some(sid) = native::token::user_sid(read) {
            debug!("{}", winlogon::token_user(sid));
        }
    }
    if let Ok(read) = native::token::query(&token, winlogon::TOKEN_GROUPS, &mut answer) {
        if let Some(count) = winlogon::groups_count(read) {
            debug!("{}", winlogon::token_groups(count));
        }
    }
    if let Ok(read) = native::token::query(&token, winlogon::TOKEN_STATISTICS, &mut answer) {
        if let Some(id) = winlogon::authentication_id(read) {
            debug!("{}", winlogon::token_logon_id(id));
        }
    }
}

/// Load and drive the GINA: read GinaDll from the Winlogon key (the default when the value is
/// absent), LoadLibraryW the DLL it names, resolve the Wlx* exports by name, and run WlxNegotiate
/// and WlxInitialize with winlogon's dispatch table. The GINA ready to drive, or None — reported —
/// when a step fails: a GINA that does not load, export or negotiate does not stop winlogon, which
/// carries on and still serves its port.
fn load_gina() -> Option<Gina> {
    let name = read_gina_dll();
    // SAFETY: the name is NUL-terminated.
    let module = unsafe { LoadLibraryW(name.units().as_ptr()) };
    if module == 0 {
        debug!("{}", gina::gina_failed(name.units(), "LoadLibraryW failed"));
        return None;
    }
    debug!("{}", gina::gina_loaded(name.units()));
    // The exports winlogon resolves by name at the load; a missing one is a GINA it cannot drive.
    let Some(negotiate) = gina_proc::<WlxNegotiate>(module, c"WlxNegotiate") else {
        debug!(
            "{}",
            gina::gina_failed(name.units(), "WlxNegotiate missing")
        );
        return None;
    };
    let Some(initialize) = gina_proc::<WlxInitialize>(module, c"WlxInitialize") else {
        debug!(
            "{}",
            gina::gina_failed(name.units(), "WlxInitialize missing")
        );
        return None;
    };
    let Some(logged_out_sas) = gina_proc::<WlxLoggedOutSas>(module, c"WlxLoggedOutSAS") else {
        debug!(
            "{}",
            gina::gina_failed(name.units(), "WlxLoggedOutSAS missing")
        );
        return None;
    };
    let Some(logged_on_sas) = gina_proc::<WlxLoggedOnSas>(module, c"WlxLoggedOnSAS") else {
        debug!(
            "{}",
            gina::gina_failed(name.units(), "WlxLoggedOnSAS missing")
        );
        return None;
    };
    // The negotiation: winlogon offers its version and takes the GINA's level, which must not be
    // above the current one.
    let mut level = 0;
    // SAFETY: the out parameter is writable.
    let answered = unsafe { negotiate(gina::WLX_CURRENT_VERSION, &raw mut level) } != 0;
    let accepted = answered && gina::negotiation_supported(level);
    debug!("{}", gina::negotiated(level, accepted));
    if !accepted {
        return None;
    }
    // The initialization: the window station's name, winlogon's stand-in handle and its dispatch
    // table go in; the GINA hands back its context.
    let winsta = wide_nul::<16>("WinSta0").unwrap_or_default();
    let mut context = core::ptr::null_mut();
    // SAFETY: the strings are NUL-terminated, the out parameter writable.
    let ok = unsafe {
        initialize(
            winsta.units().as_ptr(),
            gina::HWX_STANDIN,
            core::ptr::null_mut(),
            gina::DISPATCH_TABLE.as_ptr().cast_mut().cast(),
            &raw mut context,
        )
    } != 0;
    debug!("{}", gina::initialized(ok));
    if !ok || context.is_null() {
        return None;
    }
    Some(Gina {
        context,
        logged_out_sas,
        logged_on_sas,
    })
}

/// The GINA DLL's export `name`, resolved by name in `module`; None when the DLL does not export
/// it.
fn gina_proc<F>(module: u32, name: &CStr) -> Option<F> {
    // SAFETY: the name is NUL-terminated.
    let address = unsafe { GetProcAddress(module, name.as_ptr().cast()) };
    if address == 0 {
        return None;
    }
    // SAFETY: the address is the export's, of the signature F names (a pointer-sized word on the
    // target).
    Some(unsafe { core::mem::transmute_copy::<usize, F>(&(address as usize)) })
}

/// The GINA DLL's name from the Winlogon key's GinaDll value, read through advapi32 (the default
/// when the value is absent): a NUL-terminated buffer, for LoadLibraryW.
fn read_gina_dll() -> WideBuf<64> {
    let default = WideBuf::<64>::of(gina::DEFAULT_GINA_DLL).unwrap_or_default();
    let read = query_gina_dll();
    let name = match &read {
        Some((kind, value)) => gina::gina_dll_name(Some((*kind, value.units())), default.units()),
        None => default.units(),
    };
    let mut out = WideBuf::<64>::from_units(name).unwrap_or_default();
    // The NUL terminator LoadLibraryW's name wants; a value that leaves no room for it falls
    // back to the default.
    if out.push_units(&[0]).is_err() {
        return wide_nul::<64>(gina::DEFAULT_GINA_DLL).unwrap_or_default();
    }
    out
}

/// The GinaDll value read from the Winlogon key through advapi32: its type and its text (without
/// the NUL) in a buffer, or None when the key or the value does not read (the value absent
/// included).
fn query_gina_dll() -> Option<(u32, WideBuf<64>)> {
    let key_path = wide_nul::<128>(gina::WINLOGON_KEY)?;
    let mut key = 0u32;
    // SAFETY: the path is NUL-terminated, the out parameter writable.
    let status = unsafe {
        RegOpenKeyExW(
            gina::HKEY_LOCAL_MACHINE,
            key_path.units().as_ptr(),
            0,
            gina::KEY_QUERY_VALUE,
            &raw mut key,
        )
    };
    if status != 0 {
        return None;
    }
    let value_name = wide_nul::<16>(gina::GINA_DLL)?;
    // The size first, with no data buffer.
    let mut kind = 0u32;
    let mut size = 0u32;
    // SAFETY: as above.
    let status = unsafe {
        RegQueryValueExW(
            key,
            value_name.units().as_ptr(),
            core::ptr::null_mut(),
            &raw mut kind,
            core::ptr::null_mut(),
            &raw mut size,
        )
    };
    let found = if status == gina::ERROR_FILE_NOT_FOUND {
        None
    } else if status != 0 {
        None
    } else if gina::gina_dll_units(size).is_none() {
        // The value fills the room: no NUL terminator fits beside it, so it is unreadable.
        None
    } else {
        // The data into a buffer of its own size.
        let mut buffer = [0u16; gina::GINA_DLL_ROOM];
        let mut size = size;
        // SAFETY: as above; the buffer holds `size` bytes.
        let status = unsafe {
            RegQueryValueExW(
                key,
                value_name.units().as_ptr(),
                core::ptr::null_mut(),
                &raw mut kind,
                buffer.as_mut_ptr().cast(),
                &raw mut size,
            )
        };
        if status != 0 {
            None
        } else {
            let units = size as usize / 2;
            let text = &buffer[..units];
            let text = text.strip_suffix(&[0]).unwrap_or(text);
            Some((kind, WideBuf::from_units(text).ok()?))
        }
    };
    // SAFETY: the key handle is this process's own.
    unsafe { RegCloseKey(key) };
    found
}

/// `text` in a NUL-terminated buffer, for a Win32 call that takes a wide string.
fn wide_nul<const N: usize>(text: &str) -> Option<WideBuf<N>> {
    let mut buffer = WideBuf::<N>::of(text).ok()?;
    buffer.push_units(&[0]).ok()?;
    Some(buffer)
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

/// Serve winlogon's port: take each message on it — the session manager's connection and the
/// datagrams sent through it — and answer them. The Initial Command's request is reported (see
/// the module notes); once it has arrived — the session is up, and the connect's LocalSystem check
/// on this process is behind — a logon the GINA answered applies the session's logon token to this
/// process (see the module notes). A SAS datagram — the kernel's routing of a Ctrl+Alt+Del chord
/// recognized in the console's key-event stream — goes to the GINA's WlxLoggedOnSAS when the
/// logon was applied, and gets the ruled response (WLX_SAS_ACTION_NONE, reported, no GINA call)
/// before the logon (see [`sas`]).
///
/// The port is made with no security descriptor, so any process can connect to it today; the
/// session manager at least requires the port's server to be LocalSystem's (S-1-5-18) on its
/// connect, and the loop below answers only the connection it accepted and the datagrams the
/// kernel stamps with the System process's CLIENT_ID — a SAS from any other sender, and an Initial
/// Command from any process but the accepted client's, are dropped (see [`sas::datagram`]). A
/// security descriptor on the port itself is still required once the port does real work beyond
/// the logon flow (milestone 11).
fn serve(logon: bool, gina: Option<Gina>) -> Result<(), Status> {
    let name = WideBuf::<64>::of(PORT).map_err(|_| STATUS_NAME_TOO_LONG)?;
    let connection = port::create_port(&PortRequest {
        name: Some(name.units()),
        waitable: false,
        max_connection_info: 256,
        max_message: 256,
    })?;
    // The accepted client's server communication port, kept open for as long as its connection
    // lasts (dropping the handle would close it), and its process id: the datagrams it sends
    // arrive on the connection port's queue, taken below.
    let mut _server = None;
    let mut client = None;
    let mut applied = false;
    let state = match logon {
        true => sas::LogonState::LoggedOn,
        false => sas::LogonState::BeforeLogon,
    };
    loop {
        let Some(received) = port::receive(&connection, None)? else {
            continue;
        };
        let message = received.message;
        let sender = message.header.client_id.process;
        if message.header.kind == sas::CONNECTION_REQUEST {
            // The session manager's connection: accept it, and wake the client on the accepted
            // port's completion.
            if let Some(accepted) = port::accept(&message, 0, true)? {
                port::complete(&accepted)?;
                client = Some(sender);
                _server = Some(accepted);
            }
            continue;
        }
        match sas::datagram(message.header.kind, sender, client, message.data()) {
            sas::Datagram::Sas(sas_type) => {
                debug!("{}", sas::sas_received(sas_type));
                match sas::route(state) {
                    sas::Routing::LoggedOnSas => {
                        if let Some(gina) = &gina {
                            // SAFETY: the GINA's export, the interface's signature; the stub reads
                            // only the type.
                            let action = unsafe {
                                (gina.logged_on_sas)(gina.context, sas_type, core::ptr::null_mut())
                            };
                            debug!("{}", gina::logged_on_sas(action));
                        }
                    }
                    sas::Routing::RuledNone => {
                        debug!("{}", sas::sas_before_logon(sas::WLX_SAS_ACTION_NONE));
                    }
                }
            }
            sas::Datagram::InitialCommand => {
                debug!("{}", winlogon::initial_command(message.data()));
                if logon && !applied {
                    applied = true;
                    apply_logon();
                }
            }
            sas::Datagram::Dropped => {}
        }
    }
}
