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
//! before it (see [`sas`]). Once the token is applied, winlogon starts the Initial Command's shell
//! in session 0 — the process created while this process holds the logon token, so the shell runs
//! as the session's logon, not as LocalSystem — reports the shell's token read back through the
//! shell's own process handle, and resumes it (see [`shell`]). The port itself is created with a
//! security descriptor allowing only LocalSystem's connects, and the serve loop accepts only the
//! session manager's connection — the process that started winlogon — refusing any other (see
//! [`connect`]), so a process that is not smss never becomes the accepted client whose Initial
//! Command the logon flow trusts.

#![no_std]
#![no_main]

mod dlls;

use core::ffi::CStr;

use native::port::{self, PortRequest};
use native::{debug, Status, WideBuf, STATUS_NAME_TOO_LONG};
use winlogon::{connect, gina, sas, shell};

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

/// STATUS_UNSUCCESSFUL: a token answer too short to parse.
const STATUS_UNSUCCESSFUL: Status = 0xC000_0001;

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
/// changes nothing. The answer is whether the token was applied: the shell is started only when
/// it was, and a failed application leaves the hand-off open for a later Initial Command to
/// retry. The read-back's failure is reported and does not undo an application that succeeded.
fn apply_logon() -> bool {
    let Ok(client) = native::current_client_id() else {
        return false;
    };
    let status = match native::apply_logon_token(client.process) {
        Ok(()) => 0,
        Err(status) => status,
    };
    debug!("{}", winlogon::logon_applied(status));
    if status != 0 {
        return false;
    }
    // The token is applied; its contents are read back and reported. A read-back failure is
    // reported and does not undo the application.
    let token = match native::token::open_process_token() {
        Ok(token) => token,
        Err(status) => {
            debug!("{}", winlogon::token_not_read(status));
            return true;
        }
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
    true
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
/// process (see the module notes) and starts the Initial Command's shell (see [`shell`]). A SAS
/// datagram — the kernel's routing of a Ctrl+Alt+Del chord recognized in the console's key-event
/// stream — goes to the GINA's WlxLoggedOnSAS when the logon was applied, and gets the ruled
/// response (WLX_SAS_ACTION_NONE, reported, no GINA call) before the logon (see [`sas`]).
///
/// The port is created with the security descriptor [`connect::descriptor`] makes — one allow ACE
/// of PORT_ALL_ACCESS to LocalSystem — so the kernel refuses any other user's connect before its
/// request is queued, and the loop below accepts only the connection from the session manager's
/// process (this process's parent, the process that started winlogon), refusing any other (see
/// [`connect`]). The datagrams are answered only from the accepted client and the ones the kernel
/// stamps with the System process's CLIENT_ID — a SAS from any other sender, and an Initial
/// Command from any process but the accepted client's, are dropped (see [`sas::datagram`]).
fn serve(logon: bool, gina: Option<Gina>) -> Result<(), Status> {
    let name = WideBuf::<64>::of(PORT).map_err(|_| STATUS_NAME_TOO_LONG)?;
    let descriptor = connect::descriptor();
    let connection = port::create_port(&PortRequest {
        name: Some(name.units()),
        waitable: false,
        max_connection_info: 256,
        max_message: 256,
        security: Some(&descriptor),
    })?;
    // The session manager's identity: this process's parent, the only client the port accepts —
    // its id and its creation time, read now, while the parent's id still names it. Unread, every
    // connect is refused (the gate fails closed).
    let parent = parent_identity();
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
            // A connection request: the session manager's accepted, any other refused — the
            // refusal wakes the client with STATUS_PORT_CONNECTION_REFUSED. The sender is
            // identified past its id — a client id goes back to the table when its process ends
            // and a later process takes it, so the creation time is compared too, and a recycled
            // id's impostor is refused (see [`connect::connect_allowed`]). A client that went
            // away before its request was answered makes the answer fail with a gone-away status
            // (see [`connect::gone_away`]) — benign: reported, and the loop goes on, so a client
            // that connects and then terminates does not take the port down with it.
            let identity = identity_of(sender);
            if connect::connect_allowed(identity, parent) {
                match port::accept(&message, 0, true) {
                    Ok(Some(accepted)) => match port::complete(&accepted) {
                        Ok(()) => {
                            client = Some(sender);
                            _server = Some(accepted);
                        }
                        Err(status) if connect::gone_away(status) => {
                            debug!("{}", connect::connection_gone(sender, status));
                        }
                        Err(status) => return Err(status),
                    },
                    Ok(None) => {}
                    Err(status) if connect::gone_away(status) => {
                        debug!("{}", connect::connection_gone(sender, status));
                    }
                    Err(status) => return Err(status),
                }
            } else {
                match port::accept(&message, 0, false) {
                    Ok(_) => debug!("{}", connect::connection_refused(sender)),
                    Err(status) if connect::gone_away(status) => {
                        debug!("{}", connect::connection_gone(sender, status));
                    }
                    Err(status) => return Err(status),
                }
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
                if let shell::HandOff::ApplyThenStart = shell::hand_off(logon, applied) {
                    let ok = apply_logon();
                    applied = shell::applied_after(ok, applied);
                    if ok {
                        start_shell(message.data());
                    }
                }
            }
            sas::Datagram::Dropped => {}
        }
    }
}

/// The identity of the process `process` names: its client id and its creation time, read through
/// a handle opened on it. None when the id names no live process or the times do not read — the
/// gate treats None as a refusal, so a client that ended before its connect was answered, and a
/// recycled id's impostor, are both refused.
fn identity_of(process: u32) -> Option<connect::Identity> {
    let handle = native::open_process(native::ClientId { process, thread: 0 }).ok()?;
    let created = native::process_creation_time(&handle).ok()?;
    Some(connect::Identity { process, created })
}

/// The session manager's identity: this process's parent, read at the port's start, while the
/// parent's id still names the process that created this one.
fn parent_identity() -> Option<connect::Identity> {
    identity_of(native::parent_process_id().ok()?)
}

/// Start the Initial Command's shell in session 0: the command line the datagram carried, its
/// first word the image (made into its NT path) and the whole line the child's command line. The
/// process is created suspended — only now, once this process holds the session's logon token:
/// the kernel copies a creator's token to a child only when that token is LocalSystem's, so a
/// shell created earlier would start under LocalSystem's token — its token read back through its
/// own process handle and reported, and its first thread resumed. The shell's own token
/// materializes at its first open as the kernel's default for a child of a non-LocalSystem
/// parent, which is the session's logon; a genuine per-user hand-off needs a kernel change
/// before multi-user logon. A command line that makes no image path, and a create that fails,
/// are reported and change nothing.
fn start_shell(data: &[u8]) {
    let Some(line) = shell::command_line(data) else {
        debug!("{}", shell::not_started(connect::STATUS_INVALID_PARAMETER));
        return;
    };
    let Some(path) = shell::image_path(shell::image(line.units())) else {
        debug!("{}", shell::not_started(connect::STATUS_INVALID_PARAMETER));
        return;
    };
    let process = match native::create_process(path.units(), line.units()) {
        Ok(process) => process,
        Err(status) => {
            debug!("{}", shell::not_started(status));
            return;
        }
    };
    debug!(
        "{}",
        shell::started(line.units(), process.client_id.process)
    );
    if let Err(status) = report_shell_token(&process) {
        debug!("{}", shell::token_not_read(status));
    }
    if let Err(status) = process.resume() {
        debug!("{}", shell::not_resumed(status));
    }
}

/// The shell's token, read back through the shell's own process handle and reported: its user and
/// its logon session's id — the session's logon, which the kernel's default gives a child of a
/// non-LocalSystem parent at the token's first open. The status of the first call that failed.
fn report_shell_token(process: &native::Process) -> Result<(), Status> {
    let token = native::token::open_token_of(&process.process)?;
    let mut answer = [0u8; winlogon::ANSWER_ROOM];
    let read = native::token::query(&token, winlogon::TOKEN_USER, &mut answer)?;
    let sid = native::token::user_sid(read).ok_or(STATUS_UNSUCCESSFUL)?;
    debug!("{}", shell::token_user(sid));
    let read = native::token::query(&token, winlogon::TOKEN_STATISTICS, &mut answer)?;
    let id = winlogon::authentication_id(read).ok_or(STATUS_UNSUCCESSFUL)?;
    debug!("{}", shell::token_logon_id(id));
    Ok(())
}
