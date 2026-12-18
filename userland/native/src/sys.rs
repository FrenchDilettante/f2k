//! ntdll's calls a native program makes, wrapped safely: the runtime's seam to the system (its only
//! `unsafe` but the PEB's reads in `startup`). Handles close themselves ([`Handle`]); a process is
//! made by RtlCreateProcessParameters and RtlCreateUserProcess, its first thread suspended
//! ([`Process`]); a thread of the program's own by RtlCreateUserThread ([`Thread`]); waits, delays
//! and ends are the Nt services'; DbgPrint carries the program's lines to the debugger ([`print`]).

use core::fmt;
use core::marker::PhantomData;
use core::mem::size_of;

use crate::text::Line;

/// An NTSTATUS.
pub type Status = u32;

/// The statuses the runtime's callers meet: success, a wait's timeout, a process or thread still
/// running (its exit status until it ends), and a name or string too long for a counted string.
pub const STATUS_SUCCESS: Status = 0;
pub const STATUS_TIMEOUT: Status = 0x0000_0102;
pub const STATUS_PENDING: Status = 0x0000_0103;
pub const STATUS_NAME_TOO_LONG: Status = 0xC000_0106;

/// NtCurrentProcess and NtCurrentThread.
const CURRENT_PROCESS: u32 = 0xFFFF_FFFF;
const CURRENT_THREAD: u32 = 0xFFFF_FFFE;

/// The system-call gate's vector (int 0x2E) and the internal subsystem and logon services it
/// dispatches (the kernel's own, beside the NT and win32k tables).
const SYSCALL_VECTOR: u32 = 0x2E;
const SYS_SUBSYS_REGISTER: u32 = 0x8000_0012;
const SYS_SUBSYS_STOP: u32 = 0x8000_0014;
const SYS_LOGON_TOKEN: u32 = 0x8000_0015;

/// OBJ_CASE_INSENSITIVE: a name compares without regard to case, as smss opens its names.
pub const OBJ_CASE_INSENSITIVE: u32 = 0x40;

/// The information classes: ProcessBasicInformation, ProcessTimes and ThreadBasicInformation.
const BASIC_INFORMATION: u32 = 0;
const PROCESS_TIMES: u32 = 4;

/// PROCESS_QUERY_INFORMATION: the access a process is opened for to query it.
const PROCESS_QUERY_INFORMATION: u32 = 0x0400;

/// A UNICODE_STRING over units borrowed for `'a`.
#[repr(C)]
pub(crate) struct UnicodeString<'a> {
    length: u16,
    maximum_length: u16,
    buffer: *const u16,
    units: PhantomData<&'a [u16]>,
}

impl<'a> UnicodeString<'a> {
    /// The counted string over `units`; STATUS_NAME_TOO_LONG past a counted string's 32,767 units.
    pub(crate) fn of(units: &'a [u16]) -> Result<Self, Status> {
        let length = u16::try_from(2 * units.len()).map_err(|_| STATUS_NAME_TOO_LONG)?;
        Ok(Self {
            length,
            maximum_length: length,
            buffer: units.as_ptr(),
            units: PhantomData,
        })
    }
}

/// CLIENT_ID: a process's id and one of its threads'.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ClientId {
    pub process: u32,
    pub thread: u32,
}

/// SECTION_IMAGE_INFORMATION (0x30 bytes): what the image section says of the program a new
/// process runs.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ImageInformation {
    pub transfer_address: u32,
    pub zero_bits: u32,
    pub maximum_stack_size: u32,
    pub committed_stack_size: u32,
    pub subsystem: u32,
    pub subsystem_version: u32,
    pub gp_value: u32,
    pub image_characteristics: u16,
    pub dll_characteristics: u16,
    pub machine: u16,
    pub contains_code: u8,
    pub spare: u8,
    pub loader_flags: u32,
    pub reserved: [u32; 2],
}

/// RTL_USER_PROCESS_INFORMATION (0x44 bytes): RtlCreateUserProcess's answer.
#[repr(C)]
#[derive(Default)]
struct UserProcessInformation {
    length: u32,
    process: u32,
    thread: u32,
    client_id: ClientId,
    image: ImageInformation,
}

/// PROCESS_BASIC_INFORMATION (24 bytes) and THREAD_BASIC_INFORMATION (28 bytes): the exit status
/// first.
#[repr(C)]
#[derive(Default)]
struct BasicInformation {
    exit_status: Status,
    rest: [u32; 6],
}

/// KERNEL_USER_TIMES (32 bytes): a process's creation and exit times (FILETIMEs) and its kernel
/// and user run times (100 ns units) — ProcessTimes's answer.
#[repr(C)]
#[derive(Default)]
struct KernelUserTimes {
    create_time: u64,
    exit_time: u64,
    kernel_time: u64,
    user_time: u64,
}

const _: () = {
    assert!(size_of::<ImageInformation>() == 0x30);
    assert!(size_of::<UserProcessInformation>() == 0x44);
    assert!(size_of::<KernelUserTimes>() == 32);
};

#[link(name = "ntdll", kind = "raw-dylib", import_name_type = "undecorated")]
unsafe extern "system" {
    fn NtClose(handle: u32) -> Status;
    fn NtTerminateProcess(process: u32, status: Status) -> Status;
    fn NtTerminateThread(thread: u32, status: Status) -> Status;
    fn NtDelayExecution(alertable: u32, interval: *const i64) -> Status;
    fn NtWaitForSingleObject(handle: u32, alertable: u32, timeout: *const i64) -> Status;
    fn NtResumeThread(thread: u32, previous: *mut u32) -> Status;
    fn NtQueryInformationProcess(
        process: u32,
        class: u32,
        information: *mut u8,
        length: u32,
        returned: *mut u32,
    ) -> Status;
    fn NtOpenProcess(
        slot: *mut u32,
        access: u32,
        attributes: *mut u8,
        client_id: *const ClientId,
    ) -> Status;
    fn NtQueryInformationThread(
        thread: u32,
        class: u32,
        information: *mut BasicInformation,
        length: u32,
        returned: *mut u32,
    ) -> Status;
    #[allow(clippy::too_many_arguments)]
    fn RtlCreateProcessParameters(
        parameters: *mut usize,
        image_path_name: *const UnicodeString,
        dll_path: *const UnicodeString,
        current_directory: *const UnicodeString,
        command_line: *const UnicodeString,
        environment: usize,
        window_title: *const UnicodeString,
        desktop_info: *const UnicodeString,
        shell_info: *const UnicodeString,
        runtime_data: *const UnicodeString,
    ) -> Status;
    fn RtlDestroyProcessParameters(parameters: usize) -> Status;
    #[allow(clippy::too_many_arguments)]
    fn RtlCreateUserProcess(
        name: *const UnicodeString,
        attributes: u32,
        parameters: usize,
        process_security: usize,
        thread_security: usize,
        parent: u32,
        inherit_handles: u32,
        debug_port: u32,
        exception_port: u32,
        information: *mut UserProcessInformation,
    ) -> Status;
    #[allow(clippy::too_many_arguments)]
    fn RtlCreateUserThread(
        process: u32,
        security: usize,
        suspended: u32,
        zero_bits: u32,
        reserve: u32,
        commit: u32,
        start: extern "system" fn(u32) -> !,
        parameter: u32,
        thread: *mut u32,
        client_id: *mut ClientId,
    ) -> Status;
}

#[link(name = "ntdll", kind = "raw-dylib", import_name_type = "undecorated")]
unsafe extern "C" {
    fn DbgPrint(format: *const u8, ...) -> u32;
}

/// A status as a result.
pub(crate) fn checked(status: Status) -> Result<(), Status> {
    if status == STATUS_SUCCESS {
        Ok(())
    } else {
        Err(status)
    }
}

/// A handle the program owns, closed when dropped.
#[derive(Debug)]
pub struct Handle(u32);

impl Handle {
    /// A handle the system just gave the program, owned from here on.
    pub(crate) fn owned(raw: u32) -> Self {
        Self(raw)
    }

    /// The handle's value.
    pub fn raw(&self) -> u32 {
        self.0
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: a handle of the program's own, closed once.
        unsafe { NtClose(self.0) };
    }
}

/// The process ends with `status` (NtTerminateProcess on itself, which does not return).
pub fn terminate_process(status: Status) -> ! {
    loop {
        // SAFETY: the current process's pseudo-handle.
        unsafe { NtTerminateProcess(CURRENT_PROCESS, status) };
    }
}

/// The calling thread ends with `status` (NtTerminateThread on itself), as a native thread ends:
/// its start routine never returns.
pub fn exit_thread(status: Status) -> ! {
    loop {
        // SAFETY: the current thread's pseudo-handle.
        unsafe { NtTerminateThread(CURRENT_THREAD, status) };
    }
}

/// A relative time of `milliseconds`, in the services' 100 ns units (negative: relative).
fn relative(milliseconds: u32) -> i64 {
    -i64::from(milliseconds) * 10_000
}

/// The calling thread waits `milliseconds` (NtDelayExecution, not alertable).
pub fn delay(milliseconds: u32) {
    let interval = relative(milliseconds);
    // SAFETY: the interval, borrowed for the call.
    unsafe { NtDelayExecution(0, &raw const interval) };
}

/// How a wait ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wait {
    Signaled,
    TimedOut,
}

/// NtWaitForSingleObject on `handle`, at most `timeout` milliseconds (none: for ever), not
/// alertable.
pub fn wait(handle: &Handle, timeout: Option<u32>) -> Result<Wait, Status> {
    let interval = timeout.map(relative);
    let at = interval
        .as_ref()
        .map_or(core::ptr::null(), core::ptr::from_ref);
    // SAFETY: a handle of the program's own and the timeout, borrowed for the call (null: none).
    match unsafe { NtWaitForSingleObject(handle.0, 0, at) } {
        STATUS_SUCCESS => Ok(Wait::Signaled),
        STATUS_TIMEOUT => Ok(Wait::TimedOut),
        status => Err(status),
    }
}

/// The calling thread's CLIENT_ID (ThreadBasicInformation's, of NtCurrentThread).
pub fn current_client_id() -> Result<ClientId, Status> {
    let mut information = BasicInformation::default();
    // SAFETY: the record is the class's, of its size, on this frame.
    checked(unsafe {
        NtQueryInformationThread(
            CURRENT_THREAD,
            BASIC_INFORMATION,
            &raw mut information,
            28,
            core::ptr::null_mut(),
        )
    })?;
    Ok(ClientId {
        process: information.rest[1],
        thread: information.rest[2],
    })
}

/// The calling process's parent's id (ProcessBasicInformation's InheritedFromUniqueProcessId):
/// the process that created this one.
pub fn parent_process_id() -> Result<u32, Status> {
    let mut information = BasicInformation::default();
    // SAFETY: the record is the class's, of its size, on this frame.
    checked(unsafe {
        NtQueryInformationProcess(
            CURRENT_PROCESS,
            BASIC_INFORMATION,
            (&raw mut information).cast::<u8>(),
            24,
            core::ptr::null_mut(),
        )
    })?;
    Ok(information.rest[4])
}

/// The PEB's ProcessParameters field (NT 5.0, x86).
const PEB_PROCESS_PARAMETERS: u32 = 0x10;

/// The calling process's own process parameters block, as its PEB points at it (the PEB's
/// address from ProcessBasicInformation, then its ProcessParameters field).
fn own_parameters() -> Result<*const u8, Status> {
    let mut information = BasicInformation::default();
    // SAFETY: the record is the class's, of its size, on this frame.
    checked(unsafe {
        NtQueryInformationProcess(
            CURRENT_PROCESS,
            BASIC_INFORMATION,
            (&raw mut information).cast::<u8>(),
            24,
            core::ptr::null_mut(),
        )
    })?;
    let peb = information.rest[0];
    // SAFETY: the process's own PEB, mapped for its whole life, and its ProcessParameters field.
    Ok(unsafe { ((peb + PEB_PROCESS_PARAMETERS) as *const u32).read() as *const u8 })
}

/// A process's handle, opened by its client id for query (NtOpenProcess, no attributes): the id
/// names a live process, or the call fails — an ended process's id names nothing.
pub fn open_process(client_id: ClientId) -> Result<Handle, Status> {
    let mut raw = 0u32;
    // SAFETY: the slot on this frame, no attributes, the client id borrowed for the call.
    checked(unsafe {
        NtOpenProcess(
            &raw mut raw,
            PROCESS_QUERY_INFORMATION,
            core::ptr::null_mut(),
            &raw const client_id,
        )
    })?;
    Ok(Handle::owned(raw))
}

/// A process's creation time, a FILETIME (NtQueryInformationProcess's ProcessTimes,
/// KERNEL_USER_TIMES's CreateTime): what tells the process from a later one that took its client
/// id back when it ended.
pub fn process_creation_time(process: &Handle) -> Result<u64, Status> {
    let mut times = KernelUserTimes::default();
    // SAFETY: a handle of the program's own, the record the class's, of its size, on this frame.
    checked(unsafe {
        NtQueryInformationProcess(
            process.0,
            PROCESS_TIMES,
            (&raw mut times).cast::<u8>(),
            size_of::<KernelUserTimes>() as u32,
            core::ptr::null_mut(),
        )
    })?;
    Ok(times.create_time)
}

/// NtResumeThread: the thread's suspend count lowered; the count it had.
fn resume(thread: &Handle) -> Result<u32, Status> {
    let mut previous = 0;
    // SAFETY: a handle of the program's own and the count's slot, on this frame.
    checked(unsafe { NtResumeThread(thread.0, &raw mut previous) })?;
    Ok(previous)
}

/// A process's exit status (STATUS_PENDING while it runs).
fn process_exit_status(process: &Handle) -> Result<Status, Status> {
    let mut information = BasicInformation::default();
    // SAFETY: the record is the class's, of its size, on this frame.
    checked(unsafe {
        NtQueryInformationProcess(
            process.0,
            BASIC_INFORMATION,
            (&raw mut information).cast::<u8>(),
            24,
            core::ptr::null_mut(),
        )
    })?;
    Ok(information.exit_status)
}

/// A thread's exit status (STATUS_PENDING while it runs).
fn thread_exit_status(thread: &Handle) -> Result<Status, Status> {
    let mut information = BasicInformation::default();
    // SAFETY: the record is the class's, of its size, on this frame.
    checked(unsafe {
        NtQueryInformationThread(
            thread.0,
            BASIC_INFORMATION,
            &raw mut information,
            28,
            core::ptr::null_mut(),
        )
    })?;
    Ok(information.exit_status)
}

/// A process the program made, its first thread suspended until [`Process::resume`].
#[derive(Debug)]
pub struct Process {
    pub process: Handle,
    pub thread: Handle,
    pub client_id: ClientId,
    pub image: ImageInformation,
}

impl Process {
    /// Its first thread resumed: the suspend count it had (1 for a thread RtlCreateUserProcess
    /// left suspended).
    pub fn resume(&self) -> Result<u32, Status> {
        resume(&self.thread)
    }

    /// A wait for its end ([`wait`]).
    pub fn wait(&self, timeout: Option<u32>) -> Result<Wait, Status> {
        wait(&self.process, timeout)
    }

    /// Its exit status (STATUS_PENDING while it runs).
    pub fn exit_status(&self) -> Result<Status, Status> {
        process_exit_status(&self.process)
    }
}

/// A new process of the image at the NT path `image` (`\??\C:\...`), its command line
/// `command_line`, as smss makes one: its parameters (RtlCreateProcessParameters: the image's path
/// and the command line; the DLL path, the current directory and the environment the program's
/// own), the standard handles the calling process's own (see [`crate::create`]), then
/// RtlCreateUserProcess (the name case-insensitive, the program its parent, no handles
/// inherited, no ports); its first thread suspended.
pub fn create_process(image: &[u16], command_line: &[u16]) -> Result<Process, Status> {
    let name = UnicodeString::of(image)?;
    let line = UnicodeString::of(command_line)?;
    let mut parameters = 0usize;
    let null = core::ptr::null();
    // SAFETY: the slot on this frame, the two strings borrowed for the call, the rest null (the
    // program's own).
    checked(unsafe {
        RtlCreateProcessParameters(
            &raw mut parameters,
            &raw const name,
            null,
            null,
            &raw const line,
            0,
            null,
            null,
            null,
            null,
        )
    })?;
    // The standard handles the new block carries: the calling process's own three, so a console
    // program started here writes to the console it shares with its creator
    // (RtlCreateProcessParameters leaves them zero, the caller's to set).
    let own = own_parameters()?;
    // SAFETY: the calling process's own parameters block, mapped and readable for its whole life,
    // at least STANDARD_HANDLES_END bytes.
    let own = unsafe { core::slice::from_raw_parts(own, crate::create::STANDARD_HANDLES_END) };
    // SAFETY: the new block is this process's own memory until RtlCreateUserProcess copies it
    // into the child — mapped, writable, at least STANDARD_HANDLES_END bytes.
    let child = unsafe {
        core::slice::from_raw_parts_mut(parameters as *mut u8, crate::create::STANDARD_HANDLES_END)
    };
    crate::create::share_standard_handles(own, child);
    let mut information = UserProcessInformation::default();
    // SAFETY: the name borrowed for the call, the block ntdll just made, no descriptors, the
    // information on this frame.
    let status = unsafe {
        RtlCreateUserProcess(
            &raw const name,
            OBJ_CASE_INSENSITIVE,
            parameters,
            0,
            0,
            0,
            0,
            0,
            0,
            &raw mut information,
        )
    };
    // SAFETY: the block RtlCreateProcessParameters made, released once.
    unsafe { RtlDestroyProcessParameters(parameters) };
    checked(status)?;
    Ok(Process {
        process: Handle(information.process),
        thread: Handle(information.thread),
        client_id: information.client_id,
        image: information.image,
    })
}

/// A thread of the program's own.
#[derive(Debug)]
pub struct Thread {
    pub handle: Handle,
    pub client_id: ClientId,
}

impl Thread {
    /// Resumed: the suspend count it had.
    pub fn resume(&self) -> Result<u32, Status> {
        resume(&self.handle)
    }

    /// A wait for its end ([`wait`]).
    pub fn wait(&self, timeout: Option<u32>) -> Result<Wait, Status> {
        wait(&self.handle, timeout)
    }

    /// Its exit status (STATUS_PENDING while it runs).
    pub fn exit_status(&self) -> Result<Status, Status> {
        thread_exit_status(&self.handle)
    }
}

/// A new thread of the program's own (RtlCreateUserThread), starting at `start` with `parameter`,
/// its stack the image's sizes, suspended when asked. `start` ends the thread with [`exit_thread`].
pub fn create_thread(
    start: extern "system" fn(u32) -> !,
    parameter: u32,
    suspended: bool,
) -> Result<Thread, Status> {
    let (mut handle, mut client_id) = (0u32, ClientId::default());
    // SAFETY: the program's own process; `start` is a function that takes its one argument as
    // RtlCreateUserThread passes it and never returns; the handle and client id on this frame.
    checked(unsafe {
        RtlCreateUserThread(
            CURRENT_PROCESS,
            0,
            u32::from(suspended),
            0,
            0,
            0,
            start,
            parameter,
            &raw mut handle,
            &raw mut client_id,
        )
    })?;
    Ok(Thread {
        handle: Handle(handle),
        client_id,
    })
}

/// Register the process of client id `process_id` as the subsystem `name` (its `SubSystems` key's
/// value name, bytes) of the image-subsystem type `kind`, running the image at the path `image`
/// (bytes): the kernel's subsystem registration, STATUS_SUCCESS or its refusal (only the session
/// manager's call is served).
pub fn register_subsystem(
    name: &[u8],
    kind: u32,
    image: &[u8],
    process_id: u32,
) -> Result<(), Status> {
    let args = [
        name.as_ptr() as u32,
        name.len() as u32,
        kind,
        image.as_ptr() as u32,
        image.len() as u32,
        process_id,
    ];
    let status: u32;
    // SAFETY: the gate's protocol: EAX the service number, EDX the argument block, the NTSTATUS
    // back in EAX. The name and image are borrowed for the call, which reads them; the process
    // id is the one create_process answered.
    unsafe {
        core::arch::asm!(
            "int {vector}",
            vector = const SYSCALL_VECTOR,
            inlateout("eax") SYS_SUBSYS_REGISTER => status,
            inlateout("edx") args.as_ptr() => _,
            lateout("ecx") _
        );
    }
    checked(status)
}

/// Stop the machine for the subsystem `name` (bytes) that failed with `status`: the kernel's
/// subsystem stop, which on success never returns — the machine stops with
/// STATUS_SYSTEM_PROCESS_TERMINATED (0xC000021A), the failure's status as the stop's first
/// parameter. Only the session manager's call is served. A refused call returns, and is not
/// retried (the same refusal would come back for ever): the process ends instead with `status`
/// ([`terminate_process`]), and a session manager that ends stops the machine all the same.
pub fn stop_subsystem(name: &[u8], status: Status) -> ! {
    let args = [name.as_ptr() as u32, name.len() as u32, status];
    let answered: u32;
    // SAFETY: the gate's protocol: EAX the service number, EDX the argument block, the NTSTATUS
    // back in EAX. The name is borrowed for the call, which reads it; on success the kernel stops
    // the machine inside the call, so EAX never comes back.
    unsafe {
        core::arch::asm!(
            "int {vector}",
            vector = const SYSCALL_VECTOR,
            inlateout("eax") SYS_SUBSYS_STOP => answered,
            inlateout("edx") args.as_ptr() => _,
            lateout("ecx") _
        );
    }
    let _ = answered;
    terminate_process(status)
}

/// Give the process of client id `process_id` the session's logon token: the kernel's logon-token
/// application, which makes a primary token of the interactive logon for the process and records
/// the logon, STATUS_SUCCESS or its refusal (only a caller holding LocalSystem's token is served;
/// an id naming no live process is STATUS_INVALID_PARAMETER).
pub fn apply_logon_token(process_id: u32) -> Result<(), Status> {
    let args = [process_id];
    let status: u32;
    // SAFETY: the gate's protocol: EAX the service number, EDX the argument block, the NTSTATUS
    // back in EAX. The argument is a value, not a pointer.
    unsafe {
        core::arch::asm!(
            "int {vector}",
            vector = const SYSCALL_VECTOR,
            inlateout("eax") SYS_LOGON_TOKEN => status,
            inlateout("edx") args.as_ptr() => _,
            lateout("ecx") _
        );
    }
    checked(status)
}

/// The bytes one debugger line holds, its terminator included: DbgPrint's own buffer.
const LINE: usize = 512;

/// `arguments` formatted and sent to the debugger (DbgPrint), cut at its 511 bytes.
pub fn print(arguments: fmt::Arguments) {
    let mut line = Line::<LINE>::new();
    let _ = fmt::write(&mut line, arguments);
    // SAFETY: a format of one %s, its string NUL-terminated.
    unsafe { DbgPrint(c"%s".as_ptr().cast(), line.terminated().as_ptr()) };
}
