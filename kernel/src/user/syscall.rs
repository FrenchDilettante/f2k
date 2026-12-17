//! System-call gate (vector 0x2E) and service dispatch.
//!
//! The ABI: EAX carries the service number, EDX a pointer to the arguments in user memory, the
//! result returns in EAX. The number is read as Windows 2000's dispatcher reads it: its service
//! table in bits 12-13, the service's index in that table in its low 12 bits, the other bits
//! ignored ([`find_service`]):
//!
//! - table 0, below `nt::NT_SERVICE_LIMIT` (0xF8): ntoskrnl's system services, by Windows 2000's
//!   own numbers (ntdll's `Nt*` stubs; `nt`), the NTSTATUS in EAX;
//! - table 1, below `win32k::WIN32K_SERVICE_LIMIT` (numbers from 0x1000 to 0x127F): win32k's
//!   services, by Windows 2000's own numbers (user32's own `NtUser*` stubs; `win32k`), the NTSTATUS
//!   in EAX; the calling process connects to its window station and desktop at its first one, as
//!   Windows 2000's first win32k call makes a thread a GUI thread.
//!
//! A service of either table F2K does not serve is STATUS_NOT_IMPLEMENTED; an index past its
//! table's limit, or tables 2 and 3, STATUS_INVALID_SYSTEM_SERVICE. The F2K-internal numbers are
//! matched whole, before the tables:
//!
//! - [`SYS_CSR_CALL`]: the client-server call, ntdll's CsrClientCallServer (`csr`);
//! - [`SYS_DEBUG_PRINT`]: the debugger print, ntdll's DbgPrint (`dbgprint`);
//! - [`SYS_SUBSYS_REGISTER`]: the subsystem registration, the session manager's way of marking a
//!   process as a subsystem (`process::subsys`);
//! - [`SYS_SUBSYS_QUERY`]: the query of the subsystem registrations (`process::subsys`);
//! - [`SYS_SUBSYS_STOP`]: the subsystem stop, the session manager's way of stopping the machine
//!   when a required subsystem fails to start (`process::subsys`);
//! - [`SYS_LOGON_TOKEN`]: the logon-token application, the logon process's way of giving the
//!   session's process the logon token and recording the logon (`se`).
//!
//! With the `callback-smoke` feature, NtQuerySystemInformation of the class
//! `rtl::callback::SMOKE_INFORMATION_CLASS` is the user-mode callback diagnostic's own entry
//! (`callback::smoke`).
//!
//! The gate is a 32-bit interrupt gate at DPL 3 (so entry clears IF).
//!
//! Entry choreography: the CPU switches to the TSS ring-0 stack and pushes the ring-3 tail; the
//! stub completes a frame shared with the exception stubs; the dispatcher validates the number
//! against the service tables, probes and copies the arguments, and calls the service; the
//! return path restores registers and `iretd`s back.
//!
//! Service-side user-memory transfers ([`read_user`], [`write_user`]) are fault-tolerant: they
//! run through one copy routine whose faulting instruction the exception handler knows, and a
//! fault there resumes at the routine's fixup, so a bad user pointer is a failed transfer the
//! service reports (STATUS_ACCESS_VIOLATION), not the end of the process. The argument copy runs
//! under the running thread's attribution flag instead: a fault there ends the user process, not
//! the kernel.

use crate::level::{At, Passive};
use crate::status::{
    NtStatus,
    STATUS_ACCESS_VIOLATION,
    STATUS_INVALID_SYSTEM_SERVICE,
    STATUS_NOT_IMPLEMENTED,
};
use crate::user::TrapFrame;

/// The system-call vector: int 02Eh, above the CPU exception range.
pub const SYSCALL_VECTOR: usize = 0x2E;

/// The first byte of kernel space: the user probe limit.
pub const USER_PROBE_LIMIT: u32 = crate::mem::paging::KERNEL_BASE;

/// The internal client-server call (ntdll's CsrClientCallServer, F2K's stand-in for Windows 2000's
/// LPC request to csrss): EDX points at its four arguments — the message, the capture buffer, the
/// API number and the API data's length — which the kernel's console server answers
/// ([`crate::csr`]), the message's ReturnValue in EAX.
pub const SYS_CSR_CALL: u32 = 0x8000_0010;

/// The internal debugger print (ntdll's DbgPrint, F2K's stand-in for Windows 2000's `int 2Dh` print
/// service): EDX points at its two arguments — the text and its length in bytes — which the kernel
/// writes to COM1 ([`crate::dbgprint`]), STATUS_SUCCESS in EAX.
pub const SYS_DEBUG_PRINT: u32 = 0x8000_0011;

/// The internal subsystem registration (the session manager's way of marking the process it started
/// as a subsystem): EDX points at its six arguments — the name's pointer and length, the subsystem
/// type, the image path's pointer and length, and the client id of the process to register — which
/// the kernel records in the subsystem registry and the process's own record
/// ([`crate::process::subsys`]), STATUS_SUCCESS in EAX. Only the boot's session manager's call is
/// served; any other caller is refused.
pub const SYS_SUBSYS_REGISTER: u32 = 0x8000_0012;

/// The internal subsystem query: EDX points at its four arguments — the name's pointer and length,
/// the answer buffer's pointer and its length in bytes — which the kernel answers from the
/// subsystem registry ([`crate::process::subsys`]), STATUS_SUCCESS in EAX.
pub const SYS_SUBSYS_QUERY: u32 = 0x8000_0013;

/// The internal subsystem stop (the session manager's way of stopping the machine when a
/// required subsystem's image cannot be started): EDX points at its three arguments — the
/// subsystem name's pointer and length, and the failure's status — which the kernel stops the
/// machine with (STATUS_SYSTEM_PROCESS_TERMINATED, the status first; [`crate::process::subsys`]).
/// Only the boot's session manager's call is served; any other caller is refused. A served call
/// never returns.
pub const SYS_SUBSYS_STOP: u32 = 0x8000_0014;

/// The internal logon-token application (the logon process's way of applying the session's logon
/// token): EDX points at its one argument — the client id of the process the logon token is given
/// to — which the kernel tokens with a primary token of the interactive logon and records as the
/// session's logon ([`crate::se`]), STATUS_SUCCESS in EAX. Only a caller holding LocalSystem's
/// token is served; any other caller is refused.
pub const SYS_LOGON_TOKEN: u32 = 0x8000_0015;

/// Largest argument block the dispatcher copies onto the kernel stack. Sized up front so the gate
/// path stays allocation-free: Windows 2000's largest service F2K serves,
/// NtAccessCheckByTypeResultListAndAuditAlarmByHandle, takes seventeen arguments.
pub const MAX_ARG_BYTES: usize = 72;

/// A service: places its result in the frame's EAX slot. It is handed the passive-level token the
/// system-call entry makes, which its call context ([`crate::nt::call::NtCall`]) lends its handler.
pub type ServiceFn = fn(&mut TrapFrame, &[u32], &mut At<Passive>);

/// Where a service number's table bits sit (bits 12-13), as Windows 2000's dispatcher reads them.
pub const SERVICE_TABLE_SHIFT: u32 = 12;
pub const SERVICE_TABLE_MASK: u32 = 3;
/// The service's index in its table: the number's low 12 bits.
pub const SERVICE_INDEX_MASK: u32 = 0xFFF;
/// ntoskrnl's table (`nt`) and win32k's (`win32k`).
pub const NT_TABLE: u32 = 0;
pub const WIN32K_TABLE: u32 = 1;

/// The table a service number names (its bits 12-13).
pub fn service_table(number: u32) -> u32 {
    (number >> SERVICE_TABLE_SHIFT) & SERVICE_TABLE_MASK
}

/// The service a number names (see the module notes): its argument block's size and its handler;
/// STATUS_NOT_IMPLEMENTED for a service F2K does not serve, STATUS_INVALID_SYSTEM_SERVICE for a
/// number no table holds.
pub fn find_service(number: u32) -> Result<(u32, ServiceFn), NtStatus> {
    if number == SYS_CSR_CALL {
        return Ok(crate::csr::SERVICE);
    }
    if number == SYS_DEBUG_PRINT {
        return Ok(crate::dbgprint::SERVICE);
    }
    if number == SYS_SUBSYS_REGISTER {
        return Ok(crate::process::subsys::REGISTER_SERVICE);
    }
    if number == SYS_SUBSYS_QUERY {
        return Ok(crate::process::subsys::QUERY_SERVICE);
    }
    if number == SYS_SUBSYS_STOP {
        return Ok(crate::process::subsys::STOP_SERVICE);
    }
    if number == SYS_LOGON_TOKEN {
        return Ok(crate::se::LOGON_SERVICE);
    }
    let index = number & SERVICE_INDEX_MASK;
    match service_table(number) {
        NT_TABLE if index < crate::nt::NT_SERVICE_LIMIT => {
            crate::nt::lookup(index).ok_or(STATUS_NOT_IMPLEMENTED)
        }
        WIN32K_TABLE if index < crate::win32k::WIN32K_SERVICE_LIMIT => {
            crate::win32k::lookup(index).ok_or(STATUS_NOT_IMPLEMENTED)
        }
        _ => Err(STATUS_INVALID_SYSTEM_SERVICE),
    }
}

/// The subsystems win32k's services need: its window station (every service connects to it) and
/// its fonts (GDI's text and the font services).
pub const WIN32K_NEEDS: u32 =
    crate::boot::subsys::Subsystem::WinSta.bit() | crate::boot::subsys::Subsystem::Fonts.bit();

/// Which of win32k's needs a boot that selected `selected` left out: none, or the service is
/// refused.
pub fn win32k_missing(selected: u32) -> u32 {
    WIN32K_NEEDS & !selected
}

/// Whether win32k is there for service `number`, started now if this is the first win32k service
/// (its window station and fonts are Demand rows: `boot::start_on_demand`). A boot whose
/// `subsys=` left its window station or its fonts out refuses every win32k service with
/// STATUS_INVALID_SYSTEM_SERVICE, as Windows 2000 answers a win32k service when win32k is not
/// loaded (the shadow table's entry is empty, so the index lies past its limit), rather than serve
/// it against state it never made. The first refusal of the boot is reported on COM1, so a test
/// that used an undeclared subsystem says so.
#[cfg(target_arch = "x86")]
fn win32k_started(number: u32) -> Result<(), NtStatus> {
    use core::sync::atomic::{AtomicBool, Ordering};
    static REPORTED: AtomicBool = AtomicBool::new(false);
    let Err(missing) = crate::boot::start_on_demand(WIN32K_NEEDS) else {
        return Ok(());
    };
    debug_assert_eq!(
        missing,
        win32k_missing(crate::boot::subsys::STATE.selected_set())
    );
    if !REPORTED.swap(true, Ordering::Relaxed) {
        crate::klog!(
            Debug,
            "win32k",
            "win32k service {:#06x} refused: subsystem {} not started (subsys=), STATUS_INVALID_SYSTEM_SERVICE",
            number,
            crate::boot::subsys::Names(&crate::boot::subsys::SUBSYSTEMS, missing)
        );
    }
    Err(STATUS_INVALID_SYSTEM_SERVICE)
}

/// Probe a user range: zero length passes; otherwise it must lie below [`USER_PROBE_LIMIT`] without
/// wrapping. Violations report [`STATUS_ACCESS_VIOLATION`]; the range is never read.
pub(crate) fn probe_user_range(pointer: u32, length: u32) -> Result<(), NtStatus> {
    if length == 0 {
        return Ok(());
    }
    let end = pointer.wrapping_add(length);
    if end < pointer || end > USER_PROBE_LIMIT {
        Err(STATUS_ACCESS_VIOLATION)
    } else {
        Ok(())
    }
}

/// The running thread's user-copy attribution, in the processor's thread slots while it runs (its
/// record holds it while it does not): reached at any level, the console server's copies at the
/// dispatch level included.
#[cfg(target_arch = "x86")]
fn slots() -> &'static crate::sched::processor::ThreadSlots {
    &crate::pcr::pcr().threads
}

/// Whether the running thread is inside a user-memory copy on its process's behalf (an argument
/// copy): the exception handler attributes a kernel fault under it to the user process. Kept per
/// thread, as Windows keeps such state in the thread: a copy another thread's run interrupts
/// (a wait inside it, a switch) must not make that thread's kernel faults its process's.
#[cfg(target_arch = "x86")]
pub fn copying_user_args() -> bool {
    slots().copying_user_memory()
}

/// Clear the running thread's attribution: the exception handler's step when a fault inside a
/// user-memory copy ends the process. The copy never returns to clear it itself, and a flag left
/// set would attribute the thread's later kernel faults (its exit path's) to the user copy.
#[cfg(target_arch = "x86")]
pub fn end_user_attribution() {
    slots().set_copying_user_memory(false);
}

/// Run `body` under the running thread's attribution, putting back the state it found.
#[cfg(target_arch = "x86")]
fn with_user_attribution<T>(body: impl FnOnce() -> T) -> T {
    assert!(
        crate::sched::try_current_thread().is_some(),
        "a user-memory copy runs on a thread"
    );
    let previous = slots().set_copying_user_memory(true);
    let result = body();
    // The body may wait: the slot is this thread's again by the time it returns.
    slots().set_copying_user_memory(previous);
    result
}

// The fault-tolerant copy: cdecl `f2k_user_copy(dst, src, len)` returns the bytes not copied
// (zero on success). A fault on the `rep movsb` leaves ECX at the bytes remaining; the exception
// handler resumes such a fault at the fixup (`cpu::idt`), which returns that count.
#[cfg(target_arch = "x86")]
core::arch::global_asm!(
    ".section .text.f2k_user_copy, \"ax\"",
    ".global f2k_user_copy",
    "f2k_user_copy:",
    "    push esi",
    "    push edi",
    "    mov edi, [esp + 12]",
    "    mov esi, [esp + 16]",
    "    mov ecx, [esp + 20]",
    "    cld",
    ".global f2k_user_copy_insn",
    "f2k_user_copy_insn:",
    "    rep movsb",
    ".global f2k_user_copy_fixup",
    "f2k_user_copy_fixup:",
    "    mov eax, ecx",
    "    pop edi",
    "    pop esi",
    "    ret",
);

#[cfg(target_arch = "x86")]
unsafe extern "C" {
    fn f2k_user_copy(dst: *mut u8, src: *const u8, len: usize) -> usize;
    fn f2k_user_copy_insn();
    fn f2k_user_copy_fixup();
}

/// Where a ring-0 fault at `eip` resumes, when `eip` is the fault-tolerant copy's instruction.
#[cfg(target_arch = "x86")]
pub fn copy_fixup(eip: u32) -> Option<u32> {
    // The labels' addresses, through pointers (a direct function-item cast is provenance-lossy).
    let insn = f2k_user_copy_insn as *const () as usize as u32;
    let fixup = f2k_user_copy_fixup as *const () as usize as u32;
    (eip == insn).then_some(fixup)
}

/// Copy `len` bytes between kernel and user memory through the fault-tolerant routine.
///
/// # Safety
///
/// One side is a kernel buffer valid for `len` bytes (for writes, if it is `dst`); the other passed
/// [`probe_user_range`].
#[cfg(target_arch = "x86")]
unsafe fn user_copy(dst: *mut u8, src: *const u8, len: usize) -> Result<(), NtStatus> {
    // SAFETY: the caller's contract; a fault on the user side resumes at the routine's fixup.
    let remaining = unsafe { f2k_user_copy(dst, src, len) };
    if remaining == 0 {
        Ok(())
    } else {
        Err(STATUS_ACCESS_VIOLATION)
    }
}

/// Read `bytes` from user memory: probed, then copied fault-tolerantly. A range outside user space
/// or a page that cannot be read fails with STATUS_ACCESS_VIOLATION, `bytes` partly written.
pub fn read_user(pointer: u32, bytes: &mut [u8]) -> Result<(), NtStatus> {
    probe_user_range(pointer, bytes.len() as u32)?;
    #[cfg(target_arch = "x86")]
    {
        // SAFETY: `bytes` is the caller's buffer, and the user range passed the probe above.
        unsafe { user_copy(bytes.as_mut_ptr(), pointer as *const u8, bytes.len()) }
    }
    #[cfg(not(target_arch = "x86"))]
    {
        host::with_memory(bytes.len(), |memory| memory.read(pointer, bytes))
    }
}

/// Write `bytes` to user memory: probed, then copied fault-tolerantly. A range outside user space,
/// or a page that is not mapped writable, fails with STATUS_ACCESS_VIOLATION, partly written.
pub fn write_user(pointer: u32, bytes: &[u8]) -> Result<(), NtStatus> {
    probe_user_range(pointer, bytes.len() as u32)?;
    #[cfg(target_arch = "x86")]
    {
        // SAFETY: `bytes` is the caller's buffer, and the user range passed the probe above.
        unsafe { user_copy(pointer as *mut u8, bytes.as_ptr(), bytes.len()) }
    }
    #[cfg(not(target_arch = "x86"))]
    {
        host::with_memory(bytes.len(), |memory| memory.write(pointer, bytes))
    }
}

/// Host builds' user memory: a 32-bit address space no host pointer can stand for, so the copies
/// go through [`host::UserMemory`], the memory a test installs for its thread
/// ([`host::install`]; the NT services' host tests do). With none installed, every access
/// fails as an unmapped page does.
#[cfg(not(target_arch = "x86"))]
pub mod host {
    use super::{NtStatus, STATUS_ACCESS_VIOLATION};

    /// A user address space, as the copies see it: a range that is not all mapped fails with
    /// STATUS_ACCESS_VIOLATION.
    pub trait UserMemory {
        fn read(&self, pointer: u32, bytes: &mut [u8]) -> Result<(), NtStatus>;
        fn write(&mut self, pointer: u32, bytes: &[u8]) -> Result<(), NtStatus>;
    }

    /// A memory the tests install: shared with the test, which stages and inspects it.
    #[cfg(test)]
    pub type Shared = std::rc::Rc<core::cell::RefCell<dyn UserMemory>>;

    /// The tests' user memory: `bytes` mapped at `base`, anything else faults. A read-only page
    /// refuses every write, wherever it lands.
    #[cfg(test)]
    pub struct Page {
        base: u32,
        pub bytes: std::vec::Vec<u8>,
        writable: bool,
    }

    #[cfg(test)]
    impl Page {
        /// `bytes` mapped readable and writable at `base`.
        pub fn new(base: u32, bytes: std::vec::Vec<u8>) -> Self {
            Self {
                base,
                bytes,
                writable: true,
            }
        }

        /// `bytes` mapped read-only at `base`.
        pub fn read_only(base: u32, bytes: std::vec::Vec<u8>) -> Self {
            Self {
                base,
                bytes,
                writable: false,
            }
        }

        /// The offset of `pointer` into the page; STATUS_ACCESS_VIOLATION below it.
        fn offset(&self, pointer: u32) -> Result<usize, NtStatus> {
            Ok(pointer
                .checked_sub(self.base)
                .ok_or(STATUS_ACCESS_VIOLATION)? as usize)
        }
    }

    #[cfg(test)]
    impl UserMemory for Page {
        fn read(&self, pointer: u32, bytes: &mut [u8]) -> Result<(), NtStatus> {
            let at = self.offset(pointer)?;
            let source = self.bytes.get(at..at + bytes.len());
            bytes.copy_from_slice(source.ok_or(STATUS_ACCESS_VIOLATION)?);
            Ok(())
        }

        fn write(&mut self, pointer: u32, bytes: &[u8]) -> Result<(), NtStatus> {
            if !self.writable {
                return Err(STATUS_ACCESS_VIOLATION);
            }
            let at = self.offset(pointer)?;
            let target = self.bytes.get_mut(at..at + bytes.len());
            target
                .ok_or(STATUS_ACCESS_VIOLATION)?
                .copy_from_slice(bytes);
            Ok(())
        }
    }

    #[cfg(test)]
    std::thread_local! {
        static MEMORY: core::cell::RefCell<Option<Shared>> = const { core::cell::RefCell::new(None) };
    }

    /// Make `memory` the calling thread's user memory, until the returned guard drops.
    #[cfg(test)]
    pub fn install(memory: Shared) -> Installed {
        MEMORY.with(|slot| *slot.borrow_mut() = Some(memory));
        Installed(())
    }

    /// The installed memory's lifetime: dropping it uninstalls.
    #[cfg(test)]
    pub struct Installed(());

    #[cfg(test)]
    impl Drop for Installed {
        fn drop(&mut self) {
            MEMORY.with(|slot| *slot.borrow_mut() = None);
        }
    }

    /// Run `access` (of `length` bytes) on the installed memory; STATUS_ACCESS_VIOLATION with
    /// none. An empty access touches nothing and succeeds, as on the target.
    pub(super) fn with_memory(
        length: usize,
        access: impl FnOnce(&mut dyn UserMemory) -> Result<(), NtStatus>,
    ) -> Result<(), NtStatus> {
        if length == 0 {
            return Ok(());
        }
        #[cfg(test)]
        {
            let memory = MEMORY.with(|slot| slot.borrow().clone());
            match memory {
                Some(memory) => access(&mut *memory.borrow_mut()),
                None => Err(STATUS_ACCESS_VIOLATION),
            }
        }
        #[cfg(not(test))]
        {
            let _ = access;
            Err(STATUS_ACCESS_VIOLATION)
        }
    }
}

/// Copy `length` bytes of arguments from user memory into `out`, once the range passes
/// [`probe_user_range`]; a fault on an unmapped page is attributed to the user process.
#[cfg(target_arch = "x86")]
fn copy_user_args(
    pointer: u32,
    length: u32,
    out: &mut [u32; MAX_ARG_BYTES / 4],
) -> Result<(), NtStatus> {
    probe_user_range(pointer, length)?;
    with_user_attribution(|| {
        for (i, slot) in out.iter_mut().enumerate().take(length as usize / 4) {
            let at = (pointer + 4 * i as u32) as *const u32;
            // SAFETY: a word of the range the probe above found in user space; the flag makes a
            // fault on an unmapped page end the process rather than halt the kernel mid-copy.
            *slot = unsafe { core::ptr::read_volatile(at) };
        }
    });
    Ok(())
}

/// Dispatcher, called by the gate stub with the frame it built: 0 once the service ran, or, for a
/// thread that moved to its large stack before it ([`convert_to_gui_stack`]), where the stub moves
/// the frame and the saved segments to, on that stack, to dispatch the call again from there.
#[cfg(target_arch = "x86")]
extern "C" fn syscall_dispatch(frame: &mut TrapFrame) -> u32 {
    // Contract: the gate is raised from ring 3 only; the kernel never int 0x2Es. A ring-0 entry
    // would mean the frame has no ring-3 tail and the machine is already off the rails.
    assert_eq!(frame.cs & 3, 3, "syscall gate raised from ring 0");
    // Services run with interrupts masked: the gate cleared the flag, and the level ledger must
    // say so. Left as user mode had it (enabled), the first wait or raise/lower pair inside the
    // service would restore that state and run the rest of the service preemptible. The mask
    // excludes only this processor's other threads: across processors the structures a service
    // reaches keep their own locks (the scratch window and the frame database the PFN lock, a
    // process's page tables its address-space lock), as Windows 2000's preemptible services
    // need them to.
    crate::pcr::pcr().enter_gate();
    // The service runs at the passive level, as Windows 2000's do (masked, which grants nothing a
    // token would): it may wait, copy user memory, and raise.
    // SAFETY: an entry: the gate is raised from user mode only (asserted above), which runs at the
    // passive level, and the ledger reads it (a gate does not raise); the token is this thread's,
    // and it is dropped when the dispatch returns to user mode.
    let mut passive = unsafe { At::<Passive>::enter() };
    debug_assert_eq!(crate::pcr::pcr().current(), crate::interrupt::irql::PASSIVE);

    // A win32k service makes the thread a GUI thread, which first trades its stack for a large one
    // (Windows 2000's KiSystemService calls PsConvertToGuiThread, then dispatches again).
    if service_table(frame.eax) == WIN32K_TABLE {
        let image = convert_to_gui_stack(frame);
        if image != 0 {
            return image;
        }
    }

    if let Err(status) = serve(frame, &mut passive) {
        frame.eax = status.0;
    }

    // The service boundary is where a same-processor preemption lands: a thread the service readied
    // at strictly higher priority — or a quantum the tick ended mid-service — is switched to here,
    // before the caller returns to user mode.
    crate::sched::dispatcher::deliver_pending();
    // The user-APC window: an alertable wait that completed for a user APC (or NtContinue's test
    // alert, with more queued) redirects the return through KiUserApcDispatcher, and a terminated
    // thread's exit APC, at the head of its queue, ends it here, the service's frames unwound.
    // Nothing after this writes the frame.
    super::apc::deliver(frame);
    0
}

/// PsConvertToGuiThread's stack half, at a win32k service's entry: a thread on its ordinary stack,
/// at its own level (no callback outstanding: none is issued to a thread before it is a GUI
/// thread), takes a large one ([`crate::mem::kstacks::create_large`]), its record's stack, stack
/// top and the processor's `esp0` moved to it, and its ordinary stack parked, for the stub to
/// release once it has left it ([`gate_stack_left`]). The answer is where the entry image (the
/// saved segments, then `frame`) goes on the large stack; 0 to stay (a large stack already, or none
/// to be had: the thread's callbacks then have the ordinary stack's room).
#[cfg(target_arch = "x86")]
fn convert_to_gui_stack(frame: &TrapFrame) -> u32 {
    use crate::level::{raised, Dispatch};
    use crate::sched::DISPATCHER;
    let (ordinary, callbacks, top) = raised::<Dispatch, _>(|dispatch| {
        let dispatcher = DISPATCHER.get(dispatch);
        let record = dispatcher.thread(crate::sched::current_thread());
        (
            record.gate_stack,
            record.callback_stack,
            record.initial_stack,
        )
    });
    let at_own_level = callbacks == 0
        && frame as *const TrapFrame as u32 == super::callback::trap_frame_below(top)
        && top == ordinary.top();
    if ordinary.is_large() || !at_own_level {
        return 0;
    }
    let Some(large) = crate::mem::kstacks::create_large() else {
        return 0;
    };
    raised::<Dispatch, _>(|dispatch| {
        let mut dispatcher = DISPATCHER.get(dispatch);
        let record = dispatcher.thread_mut(crate::sched::current_thread());
        record.gate_stack = large;
        record.initial_stack = large.top();
        crate::pcr::pcr()
            .tables
            .set_ring0_stack(large.top(), dispatcher.release());
    });
    // Interrupts stay masked to the move (the gate masked them): nothing runs on this processor
    // before the stub leaves the stack, and nothing releases a parked stack but the stub's call.
    crate::mem::kstacks::park(ordinary);
    super::callback::trap_frame_below(large.top()) - SAVED_SEGMENTS
}

/// The bytes of the data segments the stub saves under the frame.
#[cfg(target_arch = "x86")]
const SAVED_SEGMENTS: u32 = 16;

/// The stub's call once it moved to the large stack: the ordinary stack it left is released.
#[cfg(target_arch = "x86")]
extern "C" fn gate_stack_left() {
    crate::mem::kstacks::release_parked();
}

/// The service the frame names, called with its arguments: it writes its result into the frame.
/// The refusals before it runs are the dispatcher's own: a number no table serves, a win32k service
/// whose process cannot connect, an argument block outside user memory.
#[cfg(target_arch = "x86")]
fn serve(frame: &mut TrapFrame, passive: &mut At<Passive>) -> Result<(), NtStatus> {
    // A Windows 2000 system service of either table, the client-server call, or the debugger
    // print.
    let (arg_bytes, service) = find_service(frame.eax)?;
    let table = service_table(frame.eax);

    // A win32k service first has win32k's window station and fonts started (at the boot's first
    // win32k service), then connects the calling process to its window station and desktop, as
    // Windows 2000's first win32k call makes a thread a GUI thread (the internal numbers' table
    // bits are 0).
    if table == WIN32K_TABLE {
        win32k_started(frame.eax)?;
        crate::win32k::winsta::connect(crate::user::args::calling_process())?;
    }

    // And runs the thread's GDI batch, as Windows 2000's dispatcher does before a win32k service
    // (KeGdiFlushUserBatch): the region deletions gdi32 queued.
    if table == WIN32K_TABLE {
        crate::win32k::region::run_batch();
    }

    let mut args = [0u32; MAX_ARG_BYTES / 4];
    copy_user_args(frame.edx, arg_bytes, &mut args)?;
    #[cfg(feature = "test-hooks")]
    let smoke = crate::boot::testhook::is(crate::boot::testhook::Hook::CallbackSmoke);
    #[cfg(feature = "test-hooks")]
    if smoke && super::callback::smoke::claims(frame.eax, &args) {
        super::callback::smoke::service(frame, &args, passive);
        return Ok(());
    }
    service(frame, &args[..arg_bytes as usize / 4], passive);
    #[cfg(feature = "test-hooks")]
    if smoke && table == WIN32K_TABLE {
        super::callback::smoke::run_once(passive);
    }
    // A service attaches to another process only for a scope inside it: the caller resumes on its
    // own address space (Windows stops on the same mismatch, APC_INDEX_MISMATCH).
    assert!(
        !crate::sched::attach::running_attached(),
        "a system service returns to user mode detached"
    );
    Ok(())
}

// Gate stub: entered from ring 3 through the DPL-3 interrupt gate.
//
// The CPU has switched to the TSS ring-0 stack and pushed EIP, CS, EFLAGS, user ESP, user SS. The
// stub completes the frame in the shared shape (vector + error pad around `pushad`, matching the
// exception stubs), calls the dispatcher, and — for every service that returns — restores the saved
// registers and `iretd`s back to ring 3. The result written into the frame's EAX slot by the
// dispatcher rides out through `popad`.
//
// The 32-bit form is spelled `iretd`: under the toolchain's integrated assembler for 32-bit x86 the
// bare `iret` assembles as the 16-bit form.
#[cfg(target_arch = "x86")]
core::arch::global_asm!(
    ".section .text.syscall_gate_stub, \"ax\"",
    ".global syscall_gate_stub",
    "syscall_gate_stub:",
    "    push 0", // error-code slot: `int` pushes no error code
    "    push {vector}",
    "    pushad", // saves EAX (number) and EDX (argument pointer)
    "    cld", // Rust code requires a forward direction flag
    // The caller's data segments, saved below the frame (see `idt::SavedSegments`): ring 3 can load
    // any selector the hardware permits (null, the TEB segment), so the kernel must never run on
    // them.
    "    mov eax, ds",
    "    push eax",
    "    mov eax, es",
    "    push eax",
    "    mov eax, fs",
    "    push eax",
    "    mov eax, gs",
    "    push eax",
    "    mov ax, {kernel_data}",
    "    mov ds, ax",
    "    mov es, ax",
    ".Lf2k_gate_dispatch:",
    "    lea eax, [esp + 16]", // frame pointer: the pushad block, above the saved segments
    "    push eax",
    "    call {dispatch}",
    "    add esp, 4", // drop the frame pointer
    // A thread that became a GUI thread moves to its large stack: the dispatcher answered where
    // the image (the saved segments and the frame) goes there. It is copied, the stack pointer
    // moved onto it, the stack left released, and the call dispatched again.
    "    test eax, eax",
    "    jz .Lf2k_gate_return",
    "    mov esi, esp",
    "    mov edi, eax",
    "    mov ecx, {image_words}",
    "    rep movsd",
    "    mov esp, eax",
    "    call {left}",
    "    jmp .Lf2k_gate_dispatch",
    ".Lf2k_gate_return:",
    // Restoring FS reloads the TEB descriptor, whose base the context switch rewrote for the
    // thread now running: a thread resumed here sees its own TEB, not the last-entered one's.
    "    pop eax",
    "    mov gs, ax",
    "    pop eax",
    "    mov fs, ax",
    "    pop eax",
    "    mov es, ax",
    "    pop eax",
    "    mov ds, ax",
    "    popad", // EAX now carries the service's result
    "    add esp, 8", // drop vector + error pad
    "    iretd", // pops EIP, CS, EFLAGS, user ESP, user SS
    vector = const SYSCALL_VECTOR as u32,
    kernel_data = const crate::cpu::gdt::KERNEL_DATA_SELECTOR,
    dispatch = sym syscall_dispatch,
    left = sym gate_stack_left,
    image_words = const super::callback::ENTRY_IMAGE_SIZE / 4,
);

// The stub address is needed by `idt::init` to register the gate.
#[cfg(target_arch = "x86")]
unsafe extern "C" {
    pub fn syscall_gate_stub();
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Probe rules: zero length passes; the range must end at or below the probe limit (an end
    /// exactly at the limit passes) and not wrap.
    #[test]
    fn probe_range_rules() {
        // Zero length: no access happens, so nothing is checked.
        assert_eq!(probe_user_range(USER_PROBE_LIMIT, 0), Ok(()));
        assert_eq!(probe_user_range(u32::MAX, 0), Ok(()));

        // Whole last user page: end exactly at the limit passes.
        let last_page = USER_PROBE_LIMIT - 0x1000;
        assert_eq!(probe_user_range(last_page, 0x1000), Ok(()));

        // Any range that crosses the limit is rejected.
        assert_eq!(
            probe_user_range(last_page + 4, 0x1000),
            Err(STATUS_ACCESS_VIOLATION)
        );
        assert_eq!(
            probe_user_range(USER_PROBE_LIMIT, 4),
            Err(STATUS_ACCESS_VIOLATION)
        );
        assert_eq!(
            probe_user_range(0xFFFF_F000, 0x1000),
            Err(STATUS_ACCESS_VIOLATION)
        );

        // A kernel address is rejected, a user address passes.
        assert_eq!(
            probe_user_range(USER_PROBE_LIMIT + 0x1000, 4),
            Err(STATUS_ACCESS_VIOLATION)
        );
        assert_eq!(probe_user_range(0x0040_0000, 4), Ok(()));

        // Wraparound is rejected even though the start looks fine.
        assert_eq!(
            probe_user_range(0xFFFF_FFF8, 8),
            Err(STATUS_ACCESS_VIOLATION)
        );
    }

    /// The user-access helpers enforce the same probe. Only rejected and zero-length ranges are
    /// pinned here: a real copy touches target-only memory.
    #[test]
    fn user_access_probes_before_touching() {
        let mut out = [0u8; 4];
        assert_eq!(
            read_user(USER_PROBE_LIMIT, &mut out),
            Err(STATUS_ACCESS_VIOLATION)
        );
        assert_eq!(
            write_user(USER_PROBE_LIMIT, &[0; 4]),
            Err(STATUS_ACCESS_VIOLATION)
        );
        assert_eq!(read_user(0x0040_0000, &mut []), Ok(()));
        assert_eq!(write_user(0x0040_0000, &[]), Ok(()));
        assert_eq!(
            read_user(0xFFFF_FFFC, &mut out),
            Err(STATUS_ACCESS_VIOLATION)
        );
    }

    /// The argument budget covers every service and is whole dwords.
    #[test]
    fn argument_budget_covers_the_registry() {
        assert_eq!(MAX_ARG_BYTES, 72);
        assert_eq!(MAX_ARG_BYTES % 4, 0);
        for arg_bytes in crate::nt::NT_SERVICES
            .iter()
            .chain(crate::win32k::WIN32K_SERVICES.iter())
            .map(|&(_, _, bytes, _)| bytes)
        {
            assert!(
                arg_bytes as usize <= MAX_ARG_BYTES,
                "service arg block {arg_bytes} exceeds the budget"
            );
            assert_eq!(arg_bytes % 4, 0);
        }
    }

    /// The documented NTSTATUS constants (public ABI).
    #[test]
    fn status_values_match_the_documented_constants() {
        assert_eq!(STATUS_ACCESS_VIOLATION.0, 0xC000_0005);
        assert_eq!(STATUS_INVALID_SYSTEM_SERVICE.0, 0xC000_001C);
    }

    /// 0x2E, above the CPU exception range.
    #[test]
    fn vector_is_the_syscall_vector() {
        assert_eq!(SYSCALL_VECTOR, 0x2E);
        assert!(SYSCALL_VECTOR > 31);
    }

    /// win32k's services need its window station and its fonts, both: a boot whose selection left
    /// either out refuses them.
    #[test]
    fn win32k_needs_its_window_station_and_its_fonts() {
        use crate::boot::subsys::{selection, Subsystem as S, SUBSYSTEMS};
        assert_eq!(win32k_missing(u32::MAX), 0);
        assert_eq!(win32k_missing(selection(&SUBSYSTEMS, 0)), WIN32K_NEEDS);
        assert_eq!(
            win32k_missing(selection(&SUBSYSTEMS, S::WinSta.bit())),
            S::Fonts.bit()
        );
        assert_eq!(
            win32k_missing(selection(&SUBSYSTEMS, S::Fonts.bit())),
            S::WinSta.bit()
        );
        let gui = crate::boot::subsys::parse(&SUBSYSTEMS, b"gui").unwrap();
        assert_eq!(win32k_missing(selection(&SUBSYSTEMS, gui)), 0);
    }

    /// A number is read as Windows 2000's dispatcher reads it: the table in bits 12-13, the index
    /// in the low 12 bits, the other bits ignored; the internal numbers whole, first.
    #[test]
    fn the_number_names_its_table_and_its_service() {
        let bytes = |number| find_service(number).map(|(bytes, _)| bytes);
        assert_eq!(bytes(0x18), Ok(4), "NtClose");
        assert_eq!(
            bytes(0x0001_0018),
            Ok(4),
            "the bits past the table's are ignored"
        );
        assert_eq!(bytes(0x119C), Ok(20), "NtUserGetObjectInformation");
        assert_eq!(bytes(0x11A2), Ok(8), "NtUserGetThreadDesktop");
        assert_eq!(bytes(0x00), Ok(24), "NtAcceptConnectPort");
        assert_eq!(
            bytes(0x1F),
            Err(STATUS_NOT_IMPLEMENTED),
            "NtCreateEventPair"
        );
        assert_eq!(bytes(0x1000), Err(STATUS_NOT_IMPLEMENTED), "NtGdiAbortDoc");
        assert_eq!(
            bytes(0xF8),
            Err(STATUS_INVALID_SYSTEM_SERVICE),
            "past ntoskrnl's"
        );
        assert_eq!(
            bytes(0x1280),
            Err(STATUS_INVALID_SYSTEM_SERVICE),
            "past win32k's"
        );
        assert_eq!(bytes(0x2000), Err(STATUS_INVALID_SYSTEM_SERVICE), "table 2");
        assert_eq!(bytes(0x3018), Err(STATUS_INVALID_SYSTEM_SERVICE), "table 3");
        assert_eq!(bytes(SYS_CSR_CALL), Ok(crate::csr::SERVICE.0));
        assert_eq!(bytes(SYS_DEBUG_PRINT), Ok(crate::dbgprint::SERVICE.0));
        assert_eq!(
            bytes(SYS_SUBSYS_REGISTER),
            Ok(crate::process::subsys::REGISTER_SERVICE.0)
        );
        assert_eq!(
            bytes(SYS_SUBSYS_QUERY),
            Ok(crate::process::subsys::QUERY_SERVICE.0)
        );
        assert_eq!(
            bytes(SYS_SUBSYS_STOP),
            Ok(crate::process::subsys::STOP_SERVICE.0)
        );
        assert_eq!(service_table(0x119C), WIN32K_TABLE);
        assert_eq!(service_table(0x18), NT_TABLE);
        for internal in [
            SYS_CSR_CALL,
            SYS_DEBUG_PRINT,
            SYS_SUBSYS_REGISTER,
            SYS_SUBSYS_QUERY,
            SYS_SUBSYS_STOP,
        ] {
            assert_eq!(service_table(internal), NT_TABLE, "no win32k connection");
        }
    }

    /// The ranges do not meet: Windows 2000's services, F2K's internal client-server call,
    /// debugger print and subsystem register, query and stop.
    #[test]
    fn the_service_ranges_do_not_meet() {
        for internal in [
            SYS_CSR_CALL,
            SYS_DEBUG_PRINT,
            SYS_SUBSYS_REGISTER,
            SYS_SUBSYS_QUERY,
            SYS_SUBSYS_STOP,
        ] {
            assert!(crate::nt::NT_SERVICE_LIMIT < internal & 0xFFFF_0000);
        }
        assert_ne!(SYS_CSR_CALL, SYS_DEBUG_PRINT);
        assert_ne!(SYS_SUBSYS_REGISTER, SYS_SUBSYS_QUERY);
        assert_ne!(SYS_SUBSYS_QUERY, SYS_SUBSYS_STOP);
        for service in [
            crate::csr::SERVICE,
            crate::dbgprint::SERVICE,
            crate::process::subsys::REGISTER_SERVICE,
            crate::process::subsys::QUERY_SERVICE,
            crate::process::subsys::STOP_SERVICE,
        ] {
            assert!((service.0 as usize) <= MAX_ARG_BYTES);
        }
    }
}
