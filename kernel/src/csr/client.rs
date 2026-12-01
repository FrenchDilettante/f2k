//! The console server's calling client (`rtl::console::Client`): what the console's rules read
//! from and write to the caller, and its control-event side.

use rtl::console::screen::ScreenBuffer;
use rtl::console::Client;

use super::ctrl::{self, Control};
use super::Staged;
use crate::nt::call::UserAddr;
use crate::status::*;

/// The calling client: its bytes read through a kernel chunk, each chunk to the serial line, then
/// to the screen buffer; and the console's input-wait event, which the client asks a handle to.
pub(super) struct Dual<'a> {
    /// The input-wait handle prepared for a call that asks for it, taken by that call (the
    /// target's: the host never serves that call).
    #[cfg_attr(not(target_arch = "x86"), allow(dead_code))]
    pub(super) input_wait_handle: &'a mut Option<Result<u32, NtStatus>>,
    /// The caller's stack guard page and the staging its writes go to (see [`Staged`]); none for
    /// a caller without one.
    pub(super) guard: Option<(u32, &'a mut Staged)>,
    /// Who calls, and the console's control-event side it connects to or raises events through;
    /// none where nothing calls (the host's tests).
    pub(super) caller: Option<(Caller, &'a mut Control)>,
    /// The calling process's name: its program's, the key of its command history. Windows
    /// 2000's kernel32 names the program when it connects to the console; F2K's server takes the
    /// name the kernel keeps for the process.
    pub(super) program: crate::process::ProcessName,
}

/// The calling process, as the console holds its processes: its object, its process group, and
/// its console (the server's index).
#[derive(Clone, Copy)]
pub(super) struct Caller {
    pub(super) process: crate::ob::ObjectId,
    pub(super) group: u32,
    pub(super) console: usize,
}

impl Client for Dual<'_> {
    /// A buffer the caller cannot name is refused before a byte reaches the screen
    /// (STATUS_ACCESS_VIOLATION, ERROR_NOACCESS to the caller); one that passed the probe but
    /// cannot be read is an invalid user buffer (ERROR_INVALID_USER_BUFFER), what was read
    /// before it shown — the two answers the bare/badptr fixture's console writes capture.
    fn show(
        &mut self,
        mut screen: Option<&mut ScreenBuffer>,
        buffer: usize,
        count: usize,
        logged: bool,
    ) -> Result<(), u32> {
        let (buffer, count) = (buffer as u32, count as u32);
        crate::user::syscall::probe_user_range(buffer, count).map_err(|status| status.0)?;
        let mut chunk = [0u8; 256];
        let mut done = 0u32;
        while done < count {
            let take = (count - done).min(chunk.len() as u32) as usize;
            UserAddr(buffer.wrapping_add(done))
                .read(&mut chunk[..take])
                .map_err(|_| STATUS_INVALID_USER_BUFFER.0)?;
            if logged {
                crate::log::debug_bytes(&chunk[..take]);
            }
            if let Some(screen) = screen.as_deref_mut() {
                screen.render(&chunk[..take]);
            }
            done += take as u32;
        }
        Ok(())
    }

    /// The server's bytes (a Unicode write's), to the serial line, then to the screen buffer.
    fn print(&mut self, screen: Option<&mut ScreenBuffer>, bytes: &[u8], logged: bool) {
        if logged {
            crate::log::debug_bytes(bytes);
        }
        if let Some(screen) = screen {
            screen.render(bytes);
        }
    }

    /// The caller's memory, refused as the services refuse it: STATUS_ACCESS_VIOLATION.
    fn read(&mut self, buffer: usize, into: &mut [u8]) -> Result<(), u32> {
        crate::user::syscall::probe_user_range(buffer as u32, into.len() as u32)
            .map_err(|status| status.0)?;
        UserAddr(buffer as u32)
            .read(into)
            .map_err(|fault| NtStatus::from(fault).0)
    }

    /// A write into the caller's stack guard page — or following one staged — is staged (see
    /// [`Staged`]); any other goes to the caller's memory at once.
    fn write(&mut self, buffer: usize, bytes: &[u8]) -> Result<(), u32> {
        crate::user::syscall::probe_user_range(buffer as u32, bytes.len() as u32)
            .map_err(|status| status.0)?;
        if let Some((guard, staged)) = &mut self.guard {
            let (start, end) = (buffer as u32, buffer as u32 + bytes.len() as u32);
            let page = *guard..guard.wrapping_add(crate::mem::paging::PAGE_SIZE);
            let touches = start < page.end && end > page.start;
            if (touches || staged.length != 0) && staged.stage(start, bytes) {
                return Ok(());
            }
        }
        UserAddr(buffer as u32)
            .write(bytes)
            .map_err(|fault| NtStatus::from(fault).0)
    }

    fn input_wait_handle(&mut self) -> Result<u32, u32> {
        self.input_wait_handle
            .take()
            .expect("the input-wait handle is prepared for the call that asks for it")
            .map_err(|status| status.0)
    }

    /// The caller joins the console's processes with its CtrlRoutine and its group.
    fn connect_ctrl(&mut self, routine: usize) -> Result<(), u32> {
        let (caller, control) = self.caller.as_mut().ok_or(STATUS_INVALID_PARAMETER.0)?;
        if control.connect(caller.process, caller.group, routine as u32, caller.console) {
            Ok(())
        } else {
            Err(STATUS_NO_MEMORY.0)
        }
    }

    /// The event raised for the group; under the kernel option `end-session`, the boot's first
    /// one is taken instead for a request for the session's end from the caller (see
    /// [`crate::session`]).
    fn generate_ctrl_event(&mut self, event: u32, group: u32) -> Result<(), u32> {
        let (caller, control) = self.caller.as_mut().ok_or(STATUS_INVALID_PARAMETER.0)?;
        if let Some(flags) = crate::session::option_flags() {
            if control.divert() {
                control.request_session_end(ctrl::SessionRequest {
                    flags,
                    caller: caller.process,
                });
                return Ok(());
            }
        }
        control.generate(event, group, caller.console)
    }

    fn program(&self) -> &[u8] {
        self.program.as_str().as_bytes()
    }
}
