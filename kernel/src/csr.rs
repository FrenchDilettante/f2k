//! The client-server runtime's stand-in: the console server kernel32's console calls reach.
//!
//! Windows 2000's kernel32 sends its console work to csrss, whose console server owns each
//! process's console handles, through ntdll's CsrClientCallServer (an LPC request on the process's
//! CSR port). F2K has no csrss (a known gap): ntdll's CsrClientCallServer raises the internal
//! service [`SYS_CSR_CALL`](crate::user::syscall::SYS_CSR_CALL) instead, and this module serves
//! the message — its header, the console API's data after it — with the
//! rules `rtl::console` holds (shared with kernel32's host tests), over the calling process's
//! console handles and the console it is attached to ([`Console`]: its modes, its screen buffer,
//! its title). Console handles stay outside the kernel's handle table, as on Windows 2000.
//!
//! The server holds several consoles ([`consoles`]): the boot's, which every program the boot
//! starts shares, and one for each program that asks for a console of its own (AllocConsole, or
//! CreateProcess's CREATE_NEW_CONSOLE), which its children share in turn. A process is attached to
//! its creator's console when it is made ([`inherit`]), to none when its creator announces it
//! DETACHED_PROCESS or CREATE_NEW_CONSOLE, to the console made for it (AllocConsole's API), to none
//! again after FreeConsole. A process with no console is answered as Windows 2000 answers it: its
//! handles name nothing (STATUS_INVALID_HANDLE), CONIN$ and CONOUT$ do not open
//! (STATUS_ACCESS_DENIED), FreeConsole is STATUS_INVALID_PARAMETER and GetConsoleWindow NULL. The
//! one screen shows one console, the foreground one, and the keyboard types into it (see
//! [`consoles`] for which).
//!
//! What a client writes reaches two places, in order: each byte goes to the serial line (COM1)
//! unchanged, as the kernel's console always has (the suite reads program output there), then
//! through the screen buffer's renderer. Only the boot console's standard handles' writes reach the
//! serial line (`rtl::console::Handles`): it stands for the file a capture redirects standard
//! output to, and a screen buffer opened by name (CONOUT$) writes to the screen alone, as does a
//! console made for a program (on the real machine, a window of its own). Under the kernel option
//! `redirected` (the harness's runs of the corpus) the standard handles' writes reach the serial
//! line alone, as the capture's redirected output never reaches the real machine's screen. After
//! each call the window's rows it changed are copied to the VGA text screen and the hardware
//! cursor follows the buffer's — the foreground console's: a change of the foreground copies its
//! whole window.
//!
//! The keyboard's bytes reach the same console from the keyboard driver's DPC ([`key_byte`]): the
//! console's producer turns them into key event records, appended to its input buffer for the
//! input APIs to serve. A producer on another transport submits the records directly instead
//! ([`key_event`]): the transport-independent seam the USB HID slice joins.
//!
//! A console's input-wait event is a notification event the server makes for the process that
//! first asks for it (kernel32, the first time it must wait on the console) and hands to it as a
//! handle; the process's handle keeps it, and it goes with the process (and the console's
//! reference with the console). After each call and each
//! keyboard byte it shows whether its console's input buffer holds records: a read the server
//! answered STATUS_PENDING waits on it.
//!
//! A Ctrl+Alt+Del chord recognized in the records either input path makes is the secure attention
//! sequence: it is queued for the console's control thread, which delivers it to winlogon's port as
//! a datagram (see [`sas`]).
//!
//! The console's control events — Ctrl+C and Ctrl+Break, from the keyboard or
//! GenerateConsoleCtrlEvent — are [`ctrl`]'s: the console's processes, and the control thread that
//! delivers each event to them. The base server's APIs F2K serves (`rtl::console::base`) come
//! through the same service: kernel32's announcement of a process it created, which puts the
//! process in its process group (and off its creator's console, for DETACHED_PROCESS and
//! CREATE_NEW_CONSOLE), and the process's shutdown level and flags, which the server
//! keeps with its entry for the session's end. So does the user server's one API
//! (`rtl::console::user`), user32's ExitWindowsEx: the request for the session's end, which the
//! control thread carries out ([`crate::session`]).

mod client;
pub mod consoles;
pub mod ctrl;
pub mod sas;
#[cfg(target_arch = "x86")]
mod servers;

use core::mem::offset_of;

use rtl::console::screen::{ScreenBuffer, DEFAULT_ATTRIBUTE};
use rtl::console::{Client, Console, CsrApiMsg, Handles, DATA_WORDS};
use rtl::pod::Pod;

use self::client::{Caller, Dual};
#[cfg(target_arch = "x86")]
use self::consoles::{Consoles, BOOT};
use self::ctrl::Control;
use crate::hal::Io;
#[cfg(target_arch = "x86")]
use crate::hal::{Hal, PLATFORM};
use crate::hw::vga::{CellMemory, TextScreen};
#[cfg(target_arch = "x86")]
use crate::level::{At, Dispatch, LevelCell, Passive};
use crate::nt::call::{NtResult, UserAddr};
use crate::ob::ObjectId;
#[cfg(target_arch = "x86")]
use crate::sched::wait::WaitableId;
use crate::status::*;
use crate::user::syscall::ServiceFn;

/// The service the dispatcher raises SYS_CSR_CALL into: its four dword arguments, and its body.
pub const SERVICE: (u32, ServiceFn) = (16, service);

/// The console server's state: its consoles and which process is attached to which (see
/// [`consoles`]), and the one the text screen shows.
#[cfg(target_arch = "x86")]
struct ConsoleServer {
    consoles: Consoles,
    /// The console whose window the text screen holds: the foreground one, once a call or a
    /// process's end has copied it there.
    shown: usize,
    /// The consoles' processes and the control events raised for them (see [`ctrl`]).
    ctrl: Control,
    /// Whether the boot's console has its first program's name for its title.
    named: bool,
    /// The writes a call made into its caller's stack guard page, kept for the caller to copy out
    /// below the server's level (see [`Staged`]).
    staged: Staged,
    /// The SAS chords recognized in the key-event stream and not yet delivered to winlogon's port
    /// (see [`sas`]).
    sas: sas::Pending,
}

/// The room for a call's staged writes: the most one call writes to its caller (a whole input
/// buffer's records, 7680 bytes; a Unicode title, 2050), with room to spare.
const STAGED_BYTES: usize = 8 * 1024;

const _: () = assert!(
    rtl::console::input::INPUT_BUFFER_RECORDS * rtl::console::input::INPUT_RECORD_BYTES
        < STAGED_BYTES
);

/// A call's writes into its caller's stack guard page, held for the copy into the caller's memory
/// below the server's level, where the fault on the guard page grows the stack as any fault on it
/// does (a fault at the server's level cannot be resolved). This is Windows 2000's shape: csrss
/// answers into the message's capture buffer, and kernel32 copies the answer into the caller's
/// buffer itself, in user mode. One contiguous run of bytes, written by one call at a time.
struct Staged {
    /// The thread whose call staged the bytes, until it has copied them out; none when free.
    owner: Option<crate::sched::thread::ThreadId>,
    /// Where the bytes go in the caller's memory.
    address: u32,
    length: usize,
    bytes: [u8; STAGED_BYTES],
}

impl Staged {
    const fn new() -> Self {
        Staged {
            owner: None,
            address: 0,
            length: 0,
            bytes: [0; STAGED_BYTES],
        }
    }

    /// Take `bytes`, bound for `address`, after what is staged already when they follow it (a
    /// write made in pieces); false, nothing taken, when another thread's bytes wait to be copied
    /// out, the bytes do not follow, or there is no room.
    fn stage(&mut self, address: u32, bytes: &[u8]) -> bool {
        if self.owner.is_some() {
            return false;
        }
        if self.length == 0 {
            self.address = address;
        } else if self.address.wrapping_add(self.length as u32) != address {
            return false;
        }
        let Some(room) = self.bytes.get_mut(self.length..self.length + bytes.len()) else {
            return false;
        };
        room.copy_from_slice(bytes);
        self.length += bytes.len();
        true
    }
}

/// The console server, at the dispatch level: the keyboard's DPC feeds it there, and the system
/// service raises there to serve a call. The dispatch token keeps the two apart: no DPC runs while
/// the service holds it, and no service starts inside a DPC.
#[cfg(target_arch = "x86")]
static SERVER: LevelCell<Dispatch, ConsoleServer> = LevelCell::new(ConsoleServer {
    consoles: Consoles::new(),
    shown: BOOT,
    ctrl: Control::new(),
    named: false,
    staged: Staged::new(),
    sas: sas::Pending::new(),
});

/// The kernel option under which the standard handles stand for a file ([`Console::redirect`]):
/// the test harness's runs of the corpus, as capture.bat redirects each program's standard output
/// and error to a file on the real machine.
pub const REDIRECTED: &[u8] = b"redirected";

/// The boot console's title, from the first program the boot loads into it: its image path (see
/// [`Console::name`]); and, under the kernel option [`REDIRECTED`], its standard handles standing
/// for a file. The programs after it share the console, its title and its standard handles'
/// redirection.
#[cfg(target_arch = "x86")]
pub fn name_console(image_path: &[u8]) {
    use crate::boot::cmdline::{kernel_command_line, kernel_option};
    let redirected = kernel_option(kernel_command_line(), REDIRECTED);
    crate::level::raised::<Dispatch, _>(|dispatch| {
        let mut server = SERVER.get(dispatch);
        if !core::mem::replace(&mut server.named, true) {
            let console = &mut server.consoles.slot(BOOT).console;
            console.name(image_path);
            if redirected {
                console.redirect();
            }
        }
    });
}

/// The console takes the text screen from the boot console (`crate::bootcon::take_over`), at the
/// boot's first program: the screen shows the fresh console's window (the boot's lines cleared),
/// the hardware cursor at its cursor.
///
/// It needs no look at the server: no program has run yet, so the console is a fresh one, whose
/// window is blank in the default attribute with the cursor home, and whose screen buffer holds no
/// change for the first call's look to copy.
pub fn take_screen<M: CellMemory, P: Io>(vga: &mut TextScreen<M, P>) {
    vga.clear(DEFAULT_ATTRIBUTE);
    vga.set_cursor(0, 0);
}

/// SYS_CSR_CALL's service: CsrClientCallServer(message, capture buffer, API number, data length),
/// answered for the calling process; then a settle point of the foreground processes (see
/// `crate::process::foreground`), whose consoles or processes the call (or an earlier change) may
/// have moved.
#[cfg(target_arch = "x86")]
fn service(frame: &mut crate::user::TrapFrame, args: &[u32], passive: &mut At<Passive>) {
    serve(frame, args, passive);
    crate::process::foreground::sync();
}

/// [`service`]'s call, served.
#[cfg(target_arch = "x86")]
fn serve(frame: &mut crate::user::TrapFrame, args: &[u32], passive: &mut At<Passive>) {
    let mut call = crate::nt::call::NtCall::new(frame, passive);
    let other = match args[2] >> 16 {
        rtl::console::base::BASE_SERVER => Some(servers::base_call_server as OtherServer),
        rtl::console::user::USER_SERVER => Some(servers::user_call_server as OtherServer),
        _ => None,
    };
    if let Some(serve) = other {
        let result = serve_message(
            UserAddr(args[0]),
            UserAddr(args[1]),
            args[2],
            args[3],
            serve,
        );
        call.finish(result);
        return;
    }
    // The server's own APIs, over its consoles rather than one console's rules.
    let own = match rtl::console::Api::try_from(args[2]) {
        Ok(rtl::console::Api::AllocConsole) => Some(allocate_console as OtherServer),
        Ok(rtl::console::Api::FreeConsole) => Some(free_console as OtherServer),
        Ok(rtl::console::Api::GetConsoleWindow) => Some(console_window as OtherServer),
        _ => None,
    };
    if let Some(serve) = own {
        let result = serve_message(
            UserAddr(args[0]),
            UserAddr(args[1]),
            args[2],
            args[3],
            serve,
        );
        call.finish(result);
        return;
    }
    // Who calls, as the console holds its processes: its object and its process group (read
    // before the call holds the process's state).
    let calling = crate::user::args::calling_process();
    let mut caller = Caller {
        process: calling.object(),
        group: calling.process_group(),
        console: BOOT,
    };
    // The input-wait handle is an object's: made (or opened) here, below the server's level,
    // where objects are made, and handed to the call that asks for it.
    let mut prepared = (args[2] == rtl::console::Api::GetInputWaitHandle.into())
        .then(|| prepare_input_wait_handle(call.passive()));
    let guard = stack_guard_page();
    let process = crate::user::args::calling_process();
    let program = process.name();
    // The process's console handles are held for the call (its lock is the process's state
    // lock), and the call is served at the server's level, raised from the lock's.
    let (mut result, staged) = process.with_console(|handles| {
        crate::level::raised::<Dispatch, _>(|dispatch| {
            let mut held = SERVER.get(dispatch);
            let server = &mut *held;
            let Some(index) = server.consoles.console_of(caller.process) else {
                // A process with no console: nothing of a console's is its to reach.
                let result = serve_message(
                    UserAddr(args[0]),
                    UserAddr(args[1]),
                    args[2],
                    args[3],
                    without_console,
                );
                return (result, false);
            };
            caller.console = index;
            // Nothing below waits: a fault in a user-memory copy resolves in place (a
            // copy-on-write page) or fails the copy; a write into the caller's stack guard page,
            // whose fault would grow the stack, is staged instead.
            let result = client_call_server(
                &mut server.consoles.slot(index).console,
                handles,
                &mut Dual {
                    input_wait_handle: &mut prepared,
                    guard: guard.map(|page| (page, &mut server.staged)),
                    caller: Some((caller, &mut server.ctrl)),
                    program,
                },
                UserAddr(args[0]),
                UserAddr(args[1]),
                args[2],
                args[3],
            );
            server.present();
            let staged = server.staged.length != 0 && server.staged.owner.is_none();
            if staged {
                server.staged.owner = Some(crate::sched::current_thread());
            }
            let input = server.input_state(index);
            let raised = server.ctrl.has_pending();
            show_input(held.release(), input, raised);
            (result, staged)
        })
    });
    if staged && copy_out_staged(call.passive()).is_err() {
        result = Err(STATUS_ACCESS_VIOLATION);
    }
    // A call refused before it reached the handle (its message unreadable) leaves it unopened.
    if let Some(Ok(handle)) = prepared {
        call.process().close_handle(handle);
    }
    call.finish(result);
}

/// A console API's answer to a process with no console (detached, or after FreeConsole), as
/// Windows 2000's kernel32 and csrss answer it: CONIN$ and CONOUT$ do not open
/// (STATUS_ACCESS_DENIED, ERROR_ACCESS_DENIED to the caller); anything else names no console
/// object (STATUS_INVALID_HANDLE: GetConsoleTitle's, GenerateConsoleCtrlEvent's, a handle's). The
/// connection to the control events is refused the same way, which kernel32 takes for a creator
/// without a console to share (see its connection).
#[cfg(target_arch = "x86")]
fn without_console(api: u32, _data: &mut [u8]) -> NtStatus {
    if api == rtl::console::Api::OpenConsole.into() {
        STATUS_ACCESS_DENIED
    } else {
        STATUS_INVALID_HANDLE
    }
}

/// STARTUPINFO's flags a console's making reads, and the show command that hides it.
#[cfg(target_arch = "x86")]
const STARTF_USESHOWWINDOW: u32 = 0x1;
#[cfg(target_arch = "x86")]
const STARTF_USECOUNTCHARS: u32 = 0x8;
#[cfg(target_arch = "x86")]
const STARTF_USEFILLATTRIBUTE: u32 = 0x10;

/// AllocConsole's API (`rtl::console::api::AllocConsole`), for the calling process: a console of
/// its own made (see [`consoles`]) — its title the one the message names, read here below the
/// server's level (a longer one keeps its first characters); its screen buffer the size and
/// attribute STARTUPINFO's flags give (else Windows 2000's defaults); hidden for SW_HIDE — the
/// process's console handles the new console's standard three (its own, which the serial line
/// does not carry), and the process connected to its control events with its CtrlRoutine. The
/// console comes to the screen unless hidden. Refused as [`consoles::Consoles::allocate`] refuses
/// it; a title the caller cannot name is STATUS_ACCESS_VIOLATION.
#[cfg(target_arch = "x86")]
fn allocate_console(_api: u32, data: &mut [u8]) -> NtStatus {
    use rtl::console::TITLE_UNITS;
    let Some(request) = rtl::console::api::AllocConsole::<u32>::from_bytes(data) else {
        return STATUS_INVALID_PARAMETER;
    };
    let mut bytes = [0u8; 2 * TITLE_UNITS];
    let length = (request.length as usize).min(TITLE_UNITS);
    if UserAddr(request.title)
        .read(&mut bytes[..2 * length])
        .is_err()
    {
        return STATUS_ACCESS_VIOLATION;
    }
    let mut title = [0u16; TITLE_UNITS];
    for (unit, pair) in title.iter_mut().zip(bytes.as_chunks::<2>().0) {
        *unit = u16::from_le_bytes(*pair);
    }
    let (width, height) = if request.flags & STARTF_USECOUNTCHARS != 0 {
        (
            (request.size & 0xFFFF) as usize,
            (request.size >> 16) as usize,
        )
    } else {
        (0, 0)
    };
    let attribute = if request.flags & STARTF_USEFILLATTRIBUTE != 0 {
        request.attribute as u16
    } else {
        DEFAULT_ATTRIBUTE
    };
    let making = consoles::Making {
        title: &title[..length],
        width,
        height,
        attribute,
        hidden: request.flags & STARTF_USESHOWWINDOW != 0
            && request.show_window == rtl::window::SW_HIDE as u32,
    };
    let calling = crate::user::args::calling_process();
    let (process, group) = (calling.object(), calling.process_group());
    calling.with_console(|handles| {
        crate::level::raised::<Dispatch, _>(|dispatch| {
            let mut server = SERVER.get(dispatch);
            let index = match server.consoles.allocate(process, &making) {
                Ok(index) => index,
                Err(status) => return status,
            };
            *handles = Handles::standard().unlogged();
            if !server.ctrl.connect(process, group, request.routine, index) {
                crate::klog!(
                    File,
                    "csr",
                    "csr: no room for a console's process's control events"
                );
            }
            server.present();
            crate::process::foreground::console_changed();
            STATUS_SUCCESS
        })
    })
}

/// FreeConsole's API, for the calling process: taken off its console (STATUS_INVALID_PARAMETER for
/// one with none), its console handles closed, no control event reaching it; the console goes
/// once no process is attached to it, its input-wait event released here, below the server's
/// level, and the screen goes back to the foreground console left.
#[cfg(target_arch = "x86")]
fn free_console(_api: u32, _data: &mut [u8]) -> NtStatus {
    let calling = crate::user::args::calling_process();
    let process = calling.object();
    let (status, event) = calling.with_console(|handles| {
        crate::level::raised::<Dispatch, _>(|dispatch| {
            let mut server = SERVER.get(dispatch);
            let index = match server.consoles.detach(process) {
                Ok(index) => index,
                Err(status) => return (status, None),
            };
            *handles = Handles::empty();
            server.ctrl.leave(process);
            let event = server.consoles.release_unused(index);
            server.present();
            crate::process::foreground::console_changed();
            (STATUS_SUCCESS, event)
        })
    });
    if let Some(event) = event {
        crate::ob::release(event);
    }
    status
}

/// GetConsoleWindow's API, for the calling process: its console's window (see [`consoles`]), 0
/// for a process with no console.
#[cfg(target_arch = "x86")]
fn console_window(_api: u32, data: &mut [u8]) -> NtStatus {
    let Some(answer) = data.get_mut(..4) else {
        return STATUS_INVALID_PARAMETER;
    };
    let process = crate::user::args::calling_process().object();
    let window = crate::level::raised::<Dispatch, _>(|dispatch| {
        let consoles = &SERVER.get(dispatch).consoles;
        consoles
            .console_of(process)
            .map_or(0, |index| consoles.window(index))
    });
    answer.copy_from_slice(&window.to_le_bytes());
    STATUS_SUCCESS
}

/// The calling thread's stack guard page: the page below its TEB's StackLimit, the one whose fault
/// grows its stack. None for a thread without a TEB.
#[cfg(target_arch = "x86")]
fn stack_guard_page() -> Option<u32> {
    use crate::user::teb::teb_field;
    let thread = crate::sched::current_thread();
    let teb = crate::level::raised::<Dispatch, _>(|dispatch| {
        crate::sched::DISPATCHER
            .get(dispatch)
            .thread(thread)
            .teb_va()
    });
    if teb == 0 {
        return None;
    }
    let limit = teb_field!(stack_limit).of(teb).read().ok()?;
    limit.checked_sub(crate::mem::paging::PAGE_SIZE)
}

/// Copy the calling thread's staged writes into its memory, below the server's level, a chunk at a
/// time (a fault on the guard page grows its stack, as the thread's own touch would); the staging
/// is free again after. The copy's refusal is the call's answer then.
#[cfg(target_arch = "x86")]
fn copy_out_staged(passive: &mut At<Passive>) -> Result<(), NtStatus> {
    let mut chunk = [0u8; 256];
    let mut done = 0;
    let mut copied = Ok(());
    loop {
        let (address, take) = {
            let mut dispatch = passive.raise::<Dispatch>();
            let staged = &SERVER.get(&mut dispatch).staged;
            let take = (staged.length - done).min(chunk.len());
            chunk[..take].copy_from_slice(&staged.bytes[done..done + take]);
            (staged.address.wrapping_add(done as u32), take)
        };
        if take == 0 || copied.is_err() {
            break;
        }
        copied = UserAddr(address).write(&chunk[..take]);
        done += take;
    }
    let mut dispatch = passive.raise::<Dispatch>();
    let staged = &mut SERVER.get(&mut dispatch).staged;
    staged.owner = None;
    staged.length = 0;
    copied.map_err(NtStatus::from)
}

/// The calling process's handle to its console's input-wait event, for the call about to ask for
/// it: a new handle on the event the console's slot holds, or on a fresh one made for the slot;
/// STATUS_INSUFFICIENT_RESOURCES when neither can be had, STATUS_INVALID_HANDLE for a process with
/// no console. The slot is read and written at the server's level, the object made and the handle
/// inserted below it. The event is the console's, as Windows 2000's console keeps its own handle to
/// it: its creator's reference is the server's, kept until the console goes (or, for the boot's,
/// until no process is left: [`release_input_event`]).
#[cfg(target_arch = "x86")]
fn prepare_input_wait_handle(passive: &mut At<Passive>) -> Result<u32, NtStatus> {
    use crate::ob::{self, EVENT_ALL_ACCESS};
    use crate::sched::event::EventKind;
    let process = crate::user::args::calling_process().object();
    let held = {
        let mut dispatch = passive.raise::<Dispatch>();
        let consoles = &mut SERVER.get(&mut dispatch).consoles;
        consoles
            .console_of(process)
            .map(|index| (index, consoles.slot(index).input_event))
    };
    let (index, held) = held.ok_or(STATUS_INVALID_HANDLE)?;
    let id = match held {
        Some(id) => id,
        None => {
            let made = ob::lock(passive)
                .create_event(EventKind::Notification, false)
                .ok_or(STATUS_INSUFFICIENT_RESOURCES)?;
            // Another call may have made one meanwhile (holding the directory opens interrupts):
            // the first one kept is the console's, and a second goes again. A process that left
            // its console meanwhile has none to wait on.
            let kept = {
                let mut dispatch = passive.raise::<Dispatch>();
                let consoles = &mut SERVER.get(&mut dispatch).consoles;
                (consoles.console_of(process) == Some(index))
                    .then(|| *consoles.slot(index).input_event.get_or_insert(made))
            };
            if kept != Some(made) {
                ob::release(made);
            }
            kept.ok_or(STATUS_INVALID_HANDLE)?
        }
    };
    ob::open(
        crate::user::args::calling_process(),
        id,
        EVENT_ALL_ACCESS,
        false,
    )
    .map(core::num::NonZeroU32::get)
    .ok_or(STATUS_INSUFFICIENT_RESOURCES)
}

#[cfg(target_arch = "x86")]
impl ConsoleServer {
    /// What the input-wait event of the console at `index` must show, when there is one: its body,
    /// and whether the console's input buffer holds records. The server holds a reference on the
    /// event (see [`prepare_input_wait_handle`]), so its body is named without the object
    /// directory, which neither the service at this level nor the keyboard DPC may take.
    fn input_state(&mut self, index: usize) -> Option<(WaitableId, bool)> {
        let slot = self.consoles.slot(index);
        let event = slot.input_event?.waitable()?;
        Some((event, slot.console.input_waiting()))
    }

    /// The text screen shows the foreground console: the rows its screen buffer changed since the
    /// last look, or its whole window when the foreground changed; the other consoles' changes go
    /// unseen. Until the graphics mode is set, that is: from then on the VGA text page is not on
    /// the screen (and in a VBE mode the legacy window may reach video memory), so its cells and
    /// cursor are left alone and every change dropped.
    fn present(&mut self) {
        let foreground = self.consoles.foreground();
        let graphics = PLATFORM.graphics_mode_set();
        for (index, slot) in self.consoles.slots().enumerate() {
            let screen = &mut slot.console.screen;
            if index != foreground || graphics {
                screen.take_damage();
            } else if self.shown != foreground {
                show_whole(screen, &mut crate::hw::vga::screen());
            } else {
                present(screen, &mut crate::hw::vga::screen());
            }
        }
        if !graphics {
            self.shown = foreground;
        }
    }
}

/// No process is left (the system is quiescent): the server's references on its consoles'
/// input-wait events go, and the events with them (the next process to ask for the handle gets a
/// fresh one), as Windows 2000's console goes with its last process.
#[cfg(target_arch = "x86")]
pub fn release_input_event() {
    loop {
        let event = crate::level::raised::<Dispatch, _>(|dispatch| {
            SERVER
                .get(dispatch)
                .consoles
                .slots()
                .find_map(|slot| slot.input_event.take())
        });
        let Some(id) = event else {
            break;
        };
        crate::ob::release(id);
    }
}

/// Set the input-wait event to show whether the console's input buffer holds records, as
/// [`ConsoleServer::input_state`] read them (nothing when no event lives), then wake the control
/// thread when a control event is `raised`. The server's cell is freed first: one cell a level.
#[cfg(target_arch = "x86")]
fn show_input(dispatch: &mut At<Dispatch>, state: Option<(WaitableId, bool)>, raised: bool) {
    let mut dispatcher = crate::sched::DISPATCHER.get(dispatch);
    if let Some((event, waiting)) = state {
        if !waiting {
            dispatcher.reset_event(event);
        } else if dispatcher.waitable(event).signal_state() <= 0 {
            dispatcher.set_event(event, crate::sched::event::EVENT_WAKE_INCREMENT);
        }
    }
    if raised {
        ctrl::wake(&mut dispatcher);
    }
}

/// The keyboard DPC's step: one key byte into the console's producer, each record it completes
/// appended to the input buffer, the lights a toggle changes asked of `lights`. What is lost is
/// logged ([`log_losses`]); the `kbd-smoke` diagnostic boot reports every record as kept.
#[cfg(target_arch = "x86")]
pub fn key_byte(
    dispatch: &mut At<Dispatch>,
    byte: u8,
    lights: &mut impl rtl::console::input::Lights,
) {
    use rtl::console::input::Append;
    let mut server = SERVER.get(dispatch);
    let foreground = server.consoles.foreground();
    let mut dropped = false;
    let mut sas = false;
    let console = &mut server.consoles.slot(foreground).console;
    let raised = console.key_byte(byte, lights, &mut |outcome, record| {
        dropped |= outcome == Append::Dropped;
        sas |= sas::is_sas(&record);
        #[cfg(feature = "test-hooks")]
        if crate::boot::testhook::is(crate::boot::testhook::Hook::KbdSmoke) {
            crate::klog!(
                Debug,
                "kbd",
                "kbd: record {} vk={:#04x} scan={:#04x} char={:#06x} state={:#06x} repeat={}{}",
                if record.key_down != 0 { "down" } else { "up" },
                record.virtual_key_code,
                record.virtual_scan_code,
                record.char,
                record.control_key_state,
                record.repeat_count,
                match outcome {
                    Append::Stored => "",
                    Append::Coalesced => " (coalesced)",
                    Append::Filtered => " (filtered)",
                    Append::Dropped => " (dropped)",
                }
            );
        }
        #[cfg(not(feature = "test-hooks"))]
        let _ = record;
    });
    // A control key's event goes to every process of the console, group 0.
    let lost = raised.is_some_and(|event| !server.ctrl.raise(event, 0, foreground));
    // A recognized SAS chord waits for the control thread to deliver to winlogon's port.
    if sas {
        server.sas.raise();
    }
    log_losses(dropped, lost);
    let input = server.input_state(foreground);
    let raised = server.ctrl.has_pending() || server.sas.has_pending();
    show_input(server.release(), input, raised);
}

/// Hand one key event record to the console, as a transport-independent producer submits it,
/// and report what became of it: how the input buffer took the record, and the control event
/// a keydown the input mode holds back raised (Ctrl+C's or Ctrl+Break's), if any. The append,
/// the raise and the line-read abort a control key also ends all live in the rtl console's
/// [`Console::key_event`], the userland half of this seam; this side just hands the record over.
#[cfg_attr(not(test), allow(dead_code))]
pub fn submit_key_event(
    console: &mut Console,
    record: rtl::console::input::KeyEventRecord,
) -> (rtl::console::input::Append, Option<u32>) {
    console.key_event(record)
}

/// The transport-independent key-event seam: a producer that decoded its transport itself
/// submits the complete key event record here, instead of feeding bytes to the console's
/// producer ([`key_byte`], the PS/2 byte path, stays the emulated machine's producer). The
/// record is appended to the input buffer under the buffer's filter; a control key the input
/// mode holds back raises its control event to every process of the console, group 0; the
/// input-wait event is updated, as after a byte.
#[cfg(target_arch = "x86")]
#[cfg_attr(not(test), allow(dead_code))]
pub fn key_event(dispatch: &mut At<Dispatch>, record: rtl::console::input::KeyEventRecord) {
    let mut server = SERVER.get(dispatch);
    let foreground = server.consoles.foreground();
    let (outcome, raised) = submit_key_event(&mut server.consoles.slot(foreground).console, record);
    #[cfg(feature = "test-hooks")]
    if crate::boot::testhook::is(crate::boot::testhook::Hook::KbdSmoke) {
        use rtl::console::input::Append;
        crate::klog!(
            Debug,
            "kbd",
            "kbd: record {} vk={:#04x} scan={:#04x} char={:#06x} state={:#06x} repeat={}{}",
            if record.key_down != 0 { "down" } else { "up" },
            record.virtual_key_code,
            record.virtual_scan_code,
            record.char,
            record.control_key_state,
            record.repeat_count,
            match outcome {
                Append::Stored => "",
                Append::Coalesced => " (coalesced)",
                Append::Filtered => " (filtered)",
                Append::Dropped => " (dropped)",
            }
        );
    }
    // A control key's event goes to every process of the console, group 0.
    let lost = raised.is_some_and(|event| !server.ctrl.raise(event, 0, foreground));
    // A recognized SAS chord waits for the control thread to deliver to winlogon's port.
    if sas::is_sas(&record) {
        server.sas.raise();
    }
    log_losses(outcome == rtl::console::input::Append::Dropped, lost);
    let input = server.input_state(foreground);
    let raised = server.ctrl.has_pending() || server.sas.has_pending();
    show_input(server.release(), input, raised);
}

/// What a key lost, to the log: a key event the full input buffer dropped, once a boot (i8042prt
/// logs one System event for its overflow); a control event the full queue dropped, each time.
#[cfg(target_arch = "x86")]
fn log_losses(dropped: bool, lost: bool) {
    if dropped {
        crate::klog!(
            File,
            "kbd",
            once,
            "kbd: input buffer full: a key event dropped"
        );
    }
    if lost {
        crate::klog!(
            File,
            "kbd",
            "kbd: control events queue full: an event dropped"
        );
    }
}

/// Start the console's control thread (see [`ctrl`]): once, at boot, before the first process.
#[cfg(target_arch = "x86")]
pub fn start_control_thread() {
    ctrl::start();
}

/// The server's step at a process's end (and at the deletion of one that never ran): it leaves its
/// console, and no control event nor the session's end reaches it from then on, as Windows 2000's
/// csrss takes a process off its console and forgets it when it ends. Its group leads nothing any
/// more (GenerateConsoleCtrlEvent refuses it). A console made for a program goes once no process
/// is attached to it: its input-wait event is released here, and the screen goes back to the
/// foreground console left. Twice is once.
#[cfg(target_arch = "x86")]
pub fn disconnect(process: ObjectId) {
    let event = crate::level::raised::<Dispatch, _>(|dispatch| {
        let mut server = SERVER.get(dispatch);
        server.ctrl.disconnect(process);
        let event = server
            .consoles
            .forget(process)
            .and_then(|index| server.consoles.release_unused(index));
        server.present();
        event
    });
    crate::process::foreground::console_changed();
    if let Some(event) = event {
        crate::ob::release(event);
    }
}

/// The server's step at NtCreateProcess: `child` is attached to `creator`'s console (none when the
/// creator has none), as Windows 2000's csrss gives a new process its creator's console until the
/// creator says otherwise (see [`announce_process`]). A server with no room for it leaves it on the
/// boot's console.
#[cfg(target_arch = "x86")]
pub fn inherit(creator: ObjectId, child: ObjectId) {
    crate::level::raised::<Dispatch, _>(|dispatch| {
        let consoles = &mut SERVER.get(dispatch).consoles;
        let console = consoles.console_of(creator);
        consoles.attach(child, console)
    });
    crate::process::foreground::console_changed();
}

/// Whether `process` is attached to the foreground console: the console's half of the foreground
/// processes (see `crate::process::foreground`), as csrss marks the processes of the console that
/// has the focus.
#[cfg(target_arch = "x86")]
pub fn on_foreground_console(process: ObjectId) -> bool {
    crate::level::raised::<Dispatch, _>(|dispatch| {
        let consoles = &SERVER.get(dispatch).consoles;
        consoles.console_of(process) == Some(consoles.foreground())
    })
}

/// The server learns of `process` (see [`ctrl`]), at its first win32k service: from then on the
/// session's end reaches it, through its windows, whether or not the console holds it. Windows
/// 2000's user32 connects each process that loads it to csrss's user server; F2K's user32 makes
/// no connection of its own, so its first service stands for it.
#[cfg(target_arch = "x86")]
pub fn know(process: ObjectId) {
    crate::level::raised::<Dispatch, _>(|dispatch| {
        SERVER.get(dispatch).ctrl.know(process);
    });
}

/// Copy what the screen buffer changed since the last look to the text screen: the window's rows
/// it touched, then the hardware cursor.
fn present<M: CellMemory, P: Io>(screen: &mut ScreenBuffer, vga: &mut TextScreen<M, P>) {
    let Some(rows) = screen.take_damage() else {
        return;
    };
    let window = screen.window();
    let width = screen.window_width();
    for row in rows.start.max(window.start)..rows.end.min(window.end) {
        vga.put_row(row - window.start, &screen.row(row)[..width]);
    }
    if let Some((row, column)) = screen.window_cursor() {
        vga.set_cursor(row, column);
    }
}

/// Copy a screen buffer's whole window to the text screen, over whatever it showed (the cells
/// outside a smaller window blank), then the hardware cursor: the screen's change to another
/// console. Its changes are taken with it.
fn show_whole<M: CellMemory, P: Io>(screen: &mut ScreenBuffer, vga: &mut TextScreen<M, P>) {
    screen.take_damage();
    vga.clear(DEFAULT_ATTRIBUTE);
    for (row, cells) in screen.window_rows().enumerate() {
        vga.put_row(row, cells);
    }
    if let Some((row, column)) = screen.window_cursor() {
        vga.set_cursor(row, column);
    }
}

/// Host builds compile the dispatch but never raise it.
#[cfg(not(target_arch = "x86"))]
fn service(
    _frame: &mut crate::user::TrapFrame,
    _args: &[u32],
    _passive: &mut crate::level::At<crate::level::Passive>,
) {
    unreachable!("the gate is the target's");
}

/// Serve one message: its header and `length` bytes of API data read from the caller's memory,
/// the API served over `handles`, and the answer written back — the capture buffer and API number
/// as the call named them, the status as the message's ReturnValue, the data as the server left it
/// (CsrClientCallServer's writes and the server's reply, as Windows 2000's port carries them). The
/// status is the answer too. Data longer than the largest API's, or not whole dwords, is
/// STATUS_INVALID_PARAMETER; a message the caller cannot name STATUS_ACCESS_VIOLATION.
pub fn client_call_server(
    console: &mut Console,
    handles: &mut Handles,
    client: &mut impl Client,
    message: UserAddr,
    capture: UserAddr,
    api: u32,
    length: u32,
) -> NtResult {
    let length = length as usize;
    if length > 4 * DATA_WORDS || !length.is_multiple_of(4) {
        return Err(STATUS_INVALID_PARAMETER);
    }
    // The message as far as the call's data goes, as Windows 2000's port copies a message's own
    // length: the rest stays zeros here, and the caller's is neither read nor written. The server
    // decodes the data as the API's message and answers it in place.
    let size = offset_of!(CsrApiMsg, data) + length;
    let mut msg = CsrApiMsg::zeroed();
    message.read(&mut msg.as_bytes_mut()[..size])?;
    let status = NtStatus(rtl::console::serve(
        console,
        handles,
        client,
        api,
        &mut msg.data,
        length,
    ));
    msg.capture_buffer = capture.raw();
    msg.api_number = api;
    msg.return_value = status.0;
    // Everything after the LPC header, which the server leaves as the caller wrote it.
    let answer = offset_of!(CsrApiMsg, capture_buffer);
    message
        .offset(answer as u32)
        .write(&msg.as_bytes()[answer..size])?;
    if status.is_success() {
        Ok(status)
    } else {
        Err(status)
    }
}

/// A server's API beside the console's: the API number, and the message's data as far as the
/// call's length goes, answered in place; the status.
#[cfg(target_arch = "x86")]
type OtherServer = fn(u32, &mut [u8]) -> NtStatus;

/// Serve one message of a server beside the console's, read and answered as [`client_call_server`]
/// reads and answers the console's: the data handed to `serve`, which answers it in place, then
/// the capture buffer, the API number, the status and the data written back.
#[cfg(target_arch = "x86")]
fn serve_message(
    message: UserAddr,
    capture: UserAddr,
    api: u32,
    length: u32,
    serve: OtherServer,
) -> NtResult {
    let length = length as usize;
    if length > 4 * DATA_WORDS || !length.is_multiple_of(4) {
        return Err(STATUS_INVALID_PARAMETER);
    }
    let size = offset_of!(CsrApiMsg, data) + length;
    let mut msg = CsrApiMsg::zeroed();
    message.read(&mut msg.as_bytes_mut()[..size])?;
    let status = serve(api, &mut msg.data.as_bytes_mut()[..length]);
    msg.capture_buffer = capture.raw();
    msg.api_number = api;
    msg.return_value = status.0;
    let answer = offset_of!(CsrApiMsg, capture_buffer);
    message
        .offset(answer as u32)
        .write(&msg.as_bytes()[answer..size])?;
    if status.is_success() {
        Ok(status)
    } else {
        Err(status)
    }
}

/// The session's end's step (see [`crate::session`]): the next of the server's processes to ask
/// to end, with its CtrlRoutine when it is one of the console's (see [`Control::next_to_end`]).
#[cfg(target_arch = "x86")]
pub fn next_to_end(caller: ObjectId) -> Option<(ObjectId, Option<u32>)> {
    crate::level::raised::<Dispatch, _>(|dispatch| SERVER.get(dispatch).ctrl.next_to_end(caller))
}

/// The session's end is done: another may be asked for.
#[cfg(target_arch = "x86")]
pub fn session_ended() {
    crate::level::raised::<Dispatch, _>(|dispatch| SERVER.get(dispatch).ctrl.session_ended());
}

#[cfg(test)]
mod tests;
