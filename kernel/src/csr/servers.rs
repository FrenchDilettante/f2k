//! The servers beside the console's that F2K's csrss stand-in serves: the base server's APIs
//! (`rtl::console::base`: a created process's announcement, the shutdown parameters) and the user
//! server's one (`rtl::console::user`: the request for the session's end), each over the calling
//! process, through [`super::serve_message`].

use rtl::pod::Pod;

use super::{ctrl, Handles, SERVER};
use crate::level::Dispatch;
use crate::status::*;

/// The base server's APIs F2K serves (`rtl::console::base`), for the calling process:
/// BasepCreateProcess (see [`announce_process`]), and BasepSetProcessShutdownParam and
/// BasepGetProcessShutdownParam (see [`set_shutdown_parameters`] and [`get_shutdown_parameters`]).
/// Any other API is STATUS_ILLEGAL_FUNCTION; data too short for the message
/// STATUS_INVALID_PARAMETER.
pub(super) fn base_call_server(api: u32, data: &mut [u8]) -> NtStatus {
    use rtl::console::base::{
        CREATE_PROCESS,
        GET_PROCESS_SHUTDOWN_PARAM,
        SET_PROCESS_SHUTDOWN_PARAM,
    };
    match api {
        CREATE_PROCESS => announce_process(data),
        SET_PROCESS_SHUTDOWN_PARAM => set_shutdown_parameters(data),
        GET_PROCESS_SHUTDOWN_PARAM => get_shutdown_parameters(data),
        _ => STATUS_ILLEGAL_FUNCTION,
    }
}

/// BasepSetProcessShutdownParam: the calling process's shutdown level and flags, kept with its
/// entry, where the session's end reads them ([`Control::next_to_end`]). Any level is kept; flags
/// holding any bit but SHUTDOWN_NORETRY leave the parameters as they were
/// (`rtl::console::base::shutdown_parameters_kept`), and either way the answer is a success, as
/// Windows 2000's caller sees it. Windows 2000's csrss keeps them for every process it knows, and
/// so does F2K's server: a process the console does not hold (a program with windows and no
/// console) is known from its call on, and the session's end reaches it at its level.
fn set_shutdown_parameters(data: &mut [u8]) -> NtStatus {
    use rtl::console::base::{shutdown_parameters_kept, ShutdownParameters};
    let Some(request) = ShutdownParameters::<u32>::from_bytes(data) else {
        return STATUS_INVALID_PARAMETER;
    };
    if !shutdown_parameters_kept(request.flags) {
        return STATUS_SUCCESS;
    }
    let caller = crate::user::args::calling_process().object();
    crate::level::raised::<Dispatch, _>(|dispatch| {
        SERVER
            .get(dispatch)
            .ctrl
            .set_shutdown_parameters(caller, request.level, request.flags)
    });
    STATUS_SUCCESS
}

/// BasepGetProcessShutdownParam: the calling process's shutdown level and flags, answered in the
/// message (the defaults, 0x280 and none, until it sets its own).
fn get_shutdown_parameters(data: &mut [u8]) -> NtStatus {
    use rtl::console::base::ShutdownParameters;
    let Some(answer) = data.get_mut(..core::mem::size_of::<ShutdownParameters<u32>>()) else {
        return STATUS_INVALID_PARAMETER;
    };
    let caller = crate::user::args::calling_process().object();
    let (level, flags) = crate::level::raised::<Dispatch, _>(|dispatch| {
        SERVER.get(dispatch).ctrl.shutdown_parameters(caller)
    });
    answer.copy_from_slice(ShutdownParameters { level, flags }.as_bytes());
    STATUS_SUCCESS
}

/// BasepCreateProcess, the creator's announcement of a process it made: the process (the
/// creator's handle to it names it) put in the creator's process group, or in a group of its own
/// for CREATE_NEW_PROCESS_GROUP, as Windows 2000's base server decides; and, for DETACHED_PROCESS
/// and CREATE_NEW_CONSOLE, taken off the creator's console, which NtCreateProcess attached it to,
/// with the console handles it inherited: a detached process has no console, and one given a new
/// console makes it when it connects (kernel32's AllocConsole API, with its startup values). A
/// handle that names no process is refused as the process services refuse it.
fn announce_process(data: &mut [u8]) -> NtStatus {
    use rtl::console::base::{
        CreateProcess,
        CREATE_NEW_CONSOLE,
        CREATE_NEW_PROCESS_GROUP,
        DETACHED_PROCESS,
    };
    let Some(request) = CreateProcess::<u32>::from_bytes(data) else {
        return STATUS_INVALID_PARAMETER;
    };
    let announced = crate::nt::object::reference_process(request.process, 0).map(|made| {
        let group = if request.creation_flags & CREATE_NEW_PROCESS_GROUP != 0 {
            made.record().id()
        } else {
            crate::user::args::calling_process().process_group()
        };
        made.record().set_process_group(group);
        if request.creation_flags & (DETACHED_PROCESS | CREATE_NEW_CONSOLE) != 0 {
            let process = made.record().object();
            made.record().with_console(|handles| {
                crate::level::raised::<Dispatch, _>(|dispatch| {
                    if SERVER.get(dispatch).consoles.attach(process, None) {
                        *handles = Handles::empty();
                        crate::process::foreground::console_changed();
                    }
                })
            });
        }
    });
    announced.map_or_else(|status| status, |()| STATUS_SUCCESS)
}

/// The user server's one API (`rtl::console::user`), for the calling process: UserpExitWindowsEx,
/// the request for the session's end, its flags checked as Windows 2000 checks them before its
/// privilege check (a bit it does not know is STATUS_ACCESS_DENIED), then taken for the control
/// thread, which ends the session once the call has returned ([`crate::session`]). A request made
/// while the session ends already changes nothing, and is answered as taken. Any other API is
/// STATUS_ILLEGAL_FUNCTION; data too short for the message STATUS_INVALID_PARAMETER.
pub(super) fn user_call_server(api: u32, data: &mut [u8]) -> NtStatus {
    use rtl::console::user::{check_flags, ExitWindowsEx, EXIT_WINDOWS_EX};
    if api != EXIT_WINDOWS_EX {
        return STATUS_ILLEGAL_FUNCTION;
    }
    let Some(request) = ExitWindowsEx::<u32>::from_bytes(data) else {
        return STATUS_INVALID_PARAMETER;
    };
    if let Err(status) = check_flags(request.flags) {
        return NtStatus(status);
    }
    // Windows 2000 refuses every action but EWX_LOGOFF here unless the caller's token holds
    // SeShutdownPrivilege enabled (ERROR_PRIVILEGE_NOT_HELD, the exitwin capture). F2K checks no
    // privilege: a known deviation, the owner's decision while F2K has no security.
    request_session_end(ctrl::SessionRequest {
        flags: request.flags,
        caller: crate::user::args::calling_process().object(),
    });
    STATUS_SUCCESS
}

/// Take `request` for the control thread, and wake it.
fn request_session_end(request: ctrl::SessionRequest) {
    crate::level::raised::<Dispatch, _>(|dispatch| {
        let mut server = SERVER.get(dispatch);
        server.ctrl.request_session_end(request);
        let pending = server.ctrl.has_pending();
        drop(server);
        if pending {
            ctrl::wake(&mut crate::sched::DISPATCHER.get(dispatch));
        }
    });
}
