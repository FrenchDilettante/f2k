//! RtlCreateUserProcess and RtlCreateUserThread: a process, or a thread, made the way Windows
//! 2000's native programs make them (smss starts csrss and winlogon so; kernel32's CreateProcess
//! does the same steps itself), over the system services.
//!
//! RtlCreateUserProcess, as Windows 2000's:
//! 1. the image file opened for execution (NtOpenFile: SYNCHRONIZE | FILE_EXECUTE, shared for
//!    reading and deleting, synchronous, never a directory), its name and the caller's OBJ_* flags
//!    in the attributes;
//! 2. an image section made of it (NtCreateSection, SEC_IMAGE, PAGE_EXECUTE), the file closed;
//! 3. the process (NtCreateProcess): the section's, the parent given (the calling process for
//!    none), its inheritable handles copied when asked, the debug and exception ports given (smss
//!    passes none);
//! 4. RTL_USER_PROCESS_INFORMATION filled: its size, the process's handle, then the section's
//!    SECTION_IMAGE_INFORMATION (NtQuerySection);
//! 5. the parameters ([`push_parameters`], RtlpInitEnvironment): the environment the block names
//!    copied into the new process, then the block itself, denormalized (its strings' buffers
//!    offsets from its start: the new process's ntdll normalizes it), its Environment the copy's
//!    address there, and the PEB's ProcessParameters pointed at it;
//! 6. the first thread ([`create_user_thread`]): suspended, at the image's entry point, the PEB its
//!    one argument, its stack the image's sizes; its handle and client id in the information.
//!
//! The process is left suspended: the caller resumes its thread (NtResumeThread), as smss does
//! once it has done what it must before the process runs. A failure past the process's creation
//! ends it (NtTerminateProcess with the failure's status) and closes its handle; the caller's block
//! is never changed.
//!
//! RtlCreateUserThread, as Windows 2000's: the stack (RtlpCreateStack: the sizes asked, the
//! calling process's image's for a zero, `rtl::stack`'s rounding and layout, in the target
//! process), the context RtlInitializeContext gives (`rtl::stack::native_context`: the parameter
//! under a zero return address, EAX 0 so the kernel records no Win32 start address), written onto
//! the new stack, and NtCreateThread; a stack whose thread was never made is released.

use core::mem::size_of;

use rtl::edge::{In, Out};
use rtl::nt::info::SectionImageInformation;
use rtl::nt::ClientId;
use rtl::params::ProcessParameters;
use rtl::pod::Pod;
use rtl::stack::{InitialTeb, Layout, PAGE};
use rtl::status::{STATUS_INVALID_PARAMETER, STATUS_SUCCESS};
use rtl::string::UnicodeString;
use rtl::sys;

use crate::service::{self, ObjectAttributes, UnnamedAttributes, CURRENT_PROCESS};

/// RTL_USER_PROCESS_INFORMATION, NT 5.0's on x86 (0x44 bytes): its size, the new process's and
/// first thread's handles, their client id, and the image section's information.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct UserProcessInformation {
    pub length: u32,
    pub process: u32,
    pub thread: u32,
    pub client_id: ClientId<u32>,
    pub image_information: SectionImageInformation,
}

const _: () = assert!(size_of::<UserProcessInformation>() == 0x44);

/// The open's and the section's arguments (see the module's first two steps).
const SYNCHRONIZE: u32 = 0x0010_0000;
const FILE_EXECUTE: u32 = 0x0020;
const FILE_SHARE_READ: u32 = 0x1;
const FILE_SHARE_DELETE: u32 = 0x4;
const FILE_SYNCHRONOUS_IO_NONALERT: u32 = 0x20;
const FILE_NON_DIRECTORY_FILE: u32 = 0x40;
const SECTION_ALL_ACCESS: u32 = 0x000F_001F;
const PAGE_EXECUTE: u32 = 0x10;
const SEC_IMAGE: u32 = 0x0100_0000;

/// The memory services' allocation types and protections.
const MEM_COMMIT: u32 = 0x1000;
const MEM_RESERVE: u32 = 0x2000;
const PAGE_READWRITE: u32 = 0x04;
const PAGE_GUARD: u32 = 0x100;

/// The PEB's ProcessParameters field (NT 5.0, x86).
const PEB_PROCESS_PARAMETERS: u32 = 0x10;

/// A handle closed when dropped.
struct Owned(u32);

impl Drop for Owned {
    fn drop(&mut self) {
        service::close(self.0);
    }
}

/// Attributes without a name, carrying `security` (a security descriptor's address, or zero).
fn unnamed(security: usize) -> UnnamedAttributes {
    UnnamedAttributes {
        length: size_of::<UnnamedAttributes>() as u32,
        root_directory: 0,
        object_name: 0,
        attributes: 0,
        security_descriptor: security,
        security_quality_of_service: 0,
    }
}

/// Steps 1 and 2: the image section of the file `name` names, opened with the OBJ_* flags
/// `attributes`.
fn image_section(name: &UnicodeString, attributes: u32, security: usize) -> Result<Owned, u32> {
    let attributes = ObjectAttributes {
        length: size_of::<ObjectAttributes>() as u32,
        root_directory: 0,
        object_name: name,
        attributes,
        security_descriptor: security,
        security_quality_of_service: 0,
    };
    let file = Owned(service::open_file(
        &attributes,
        SYNCHRONIZE | FILE_EXECUTE,
        FILE_SHARE_READ | FILE_SHARE_DELETE,
        FILE_SYNCHRONOUS_IO_NONALERT | FILE_NON_DIRECTORY_FILE,
    )?);
    service::create_section(SECTION_ALL_ACCESS, PAGE_EXECUTE, SEC_IMAGE, file.0).map(Owned)
}

/// `bytes` written into `process` at a fresh committed region of their size: its address there.
fn copy_into(process: u32, bytes: &[u8]) -> Result<u32, u32> {
    let (at, _) = service::allocate_virtual_memory_in(
        process,
        0,
        bytes.len() as u32,
        MEM_COMMIT,
        PAGE_READWRITE,
    )?;
    // SAFETY: a region just committed in another process (or, for the calling process, one nothing
    // references yet).
    match unsafe { service::write_virtual_memory(process, at, bytes) } {
        STATUS_SUCCESS => Ok(at),
        status => Err(status),
    }
}

/// A status as a result.
fn checked(status: u32) -> Result<(), u32> {
    if status == STATUS_SUCCESS {
        Ok(())
    } else {
        Err(status)
    }
}

/// Step 5 (RtlpInitEnvironment): the environment and the block `block` written into `process`,
/// the PEB at `peb` pointed at the block's copy. The caller's block is read, never changed: the
/// copy is the one denormalized and given the environment's new address.
///
/// # Safety
///
/// `block` is a process parameters block, readable for its Length bytes, and its Environment null
/// or an environment block in committed memory.
unsafe fn push_parameters(
    process: u32,
    peb: u32,
    block: *const ProcessParameters<usize>,
) -> Result<(), u32> {
    let base = block as usize;
    // SAFETY: the caller's block (the function's contract), read unaligned.
    let mut header = unsafe { In::new(block) }.read();
    let environment = if header.environment == 0 {
        0
    } else {
        // SAFETY: the block's environment (the function's contract).
        unsafe {
            crate::env::with_environment_block(header.environment, |units| {
                copy_into(process, rtl::pod::slice_bytes(units))
            })
        }?
    };
    let length = header.length as usize;
    if length < size_of::<ProcessParameters<usize>>() {
        return Err(STATUS_INVALID_PARAMETER);
    }
    header.denormalize(base);
    header.environment = environment as usize;
    let (at, _) = service::allocate_virtual_memory_in(
        process,
        0,
        header.maximum_length.max(header.length),
        MEM_COMMIT,
        PAGE_READWRITE,
    )?;
    let strings = (base + size_of::<ProcessParameters<usize>>()) as *const u8;
    let strings_length = length - size_of::<ProcessParameters<usize>>();
    // SAFETY: the block's strings, right after its structure, within its Length (the function's
    // contract).
    let strings = unsafe { core::slice::from_raw_parts(strings, strings_length) };
    let pointer = at;
    // SAFETY: the three writes go into the new process: the region just committed there, and its
    // PEB's ProcessParameters, which nothing of it reads before its thread runs.
    checked(unsafe { service::write_virtual_memory(process, at, header.as_bytes()) })?;
    // SAFETY: as above.
    checked(unsafe {
        service::write_virtual_memory(
            process,
            at + size_of::<ProcessParameters<usize>>() as u32,
            strings,
        )
    })?;
    // SAFETY: as above.
    checked(unsafe {
        service::write_virtual_memory(process, peb + PEB_PROCESS_PARAMETERS, pointer.as_bytes())
    })
}

/// What RtlCreateUserProcess's caller gave, read: the image's NT path, the open's OBJ_* flags, the
/// parameters block, the security descriptors, the parent, the handles' inheritance and the ports.
struct Request {
    name: UnicodeString,
    attributes: u32,
    parameters: *const ProcessParameters<usize>,
    process_security: usize,
    thread_security: usize,
    parent: u32,
    inherit_handles: bool,
    ports: [u32; 2],
}

/// RtlCreateUserProcess's steps 3 to 6 over the section, into `information`; the process's handle
/// is in `information` once made.
///
/// # Safety
///
/// As [`rtl_create_user_process`]'s, for the request's parameters block.
unsafe fn create_in(
    request: &Request,
    section: &Owned,
    information: &mut UserProcessInformation,
) -> Result<(), u32> {
    let parent = if request.parent == 0 {
        CURRENT_PROCESS
    } else {
        request.parent
    };
    information.process = service::create_process(
        &unnamed(request.process_security),
        parent,
        request.inherit_handles,
        section.0,
        request.ports,
    )?;
    let process = information.process;
    information.image_information = service::query_section_image(section.0)?;
    let peb = service::query_process_basic(process)?.peb_base_address;
    // SAFETY: the caller's block (the function's contract).
    unsafe { push_parameters(process, peb, request.parameters) }?;
    let image = information.image_information;
    let stack = StackRequest {
        zero_bits: image.zero_bits,
        reserve: image.maximum_stack_size,
        commit: image.committed_stack_size,
    };
    // SAFETY: a new process's first thread, at its image's entry point with its PEB: the code and
    // the stack are the new process's own.
    let (thread, client_id) = unsafe {
        create_user_thread(
            process,
            request.thread_security,
            true,
            stack,
            image.transfer_address,
            peb,
        )
    }?;
    information.thread = thread;
    information.client_id = client_id;
    Ok(())
}

/// RtlCreateUserProcess(NtImagePathName, Attributes, ProcessParameters, ProcessSecurityDescriptor,
/// ThreadSecurityDescriptor, ParentProcess, InheritHandles, DebugPort, ExceptionPort,
/// ProcessInformation): a new process of the image the NT path names, its first thread suspended
/// (see the module notes); RTL_USER_PROCESS_INFORMATION filled. STATUS_INVALID_PARAMETER without a
/// name, a block or a place for the information; the failing service's status otherwise.
///
/// # Safety
///
/// `name` is null or a UNICODE_STRING whose buffer holds its length; `parameters` is null or a
/// process parameters block, readable for its Length bytes, its Environment null or an environment
/// block; `information` is null or writable; the descriptors are null or security descriptors.
#[allow(clippy::too_many_arguments)]
#[unsafe(export_name = "f2k_export_RtlCreateUserProcess")]
pub unsafe extern "system" fn rtl_create_user_process(
    name: *const UnicodeString,
    attributes: u32,
    parameters: *const ProcessParameters<usize>,
    process_security: usize,
    thread_security: usize,
    parent: u32,
    inherit_handles: u32,
    debug_port: u32,
    exception_port: u32,
    information: *mut UserProcessInformation,
) -> u32 {
    // SAFETY: the caller's string, when given (the function's contract).
    let name = unsafe { In::optional(name) };
    // SAFETY: the caller's out parameter, when given (the function's contract).
    let out = unsafe { Out::optional(information) };
    let (Some(name), Some(mut out)) = (name, out) else {
        return STATUS_INVALID_PARAMETER;
    };
    if parameters.is_null() {
        return STATUS_INVALID_PARAMETER;
    }
    let request = Request {
        name: name.read(),
        attributes,
        parameters,
        process_security,
        thread_security,
        parent,
        inherit_handles: inherit_handles & 0xFF != 0,
        ports: [debug_port, exception_port],
    };
    let mut made = UserProcessInformation {
        length: size_of::<UserProcessInformation>() as u32,
        ..UserProcessInformation::default()
    };
    let section = match image_section(&request.name, request.attributes, process_security) {
        Ok(section) => section,
        Err(status) => return status,
    };
    // SAFETY: the caller's block (the function's contract).
    let result = unsafe { create_in(&request, &section, &mut made) };
    if let Err(status) = result {
        if made.process != 0 {
            service::terminate_process(made.process, status);
            service::close(made.process);
        }
        return status;
    }
    out.set(made);
    STATUS_SUCCESS
}

/// A new thread's stack, as RtlCreateUserThread's caller asks it: the zero bits its address must
/// leave clear (unused: the memory services place it anywhere), its reservation and its commit
/// (zero: the calling process's image's).
#[derive(Clone, Copy)]
struct StackRequest {
    zero_bits: u32,
    reserve: u32,
    commit: u32,
}

/// RtlpCreateStack: the stack `request` asks for, in `process`: its INITIAL_TEB.
fn create_stack(process: u32, request: StackRequest) -> Result<InitialTeb, u32> {
    let _ = request.zero_bits;
    let (image_reserve, image_commit) = own_image_stack();
    let reserve = if request.reserve == 0 {
        image_reserve
    } else {
        request.reserve
    };
    let commit = if request.commit == 0 {
        image_commit
    } else {
        request.commit
    };
    let (reserve, commit) = rtl::stack::stack_sizes(reserve, commit);
    let (base, size) =
        service::allocate_virtual_memory_in(process, 0, reserve, MEM_RESERVE, PAGE_READWRITE)?;
    let layout = Layout::new(base as usize, size as usize, commit);
    let made = service::allocate_virtual_memory_in(
        process,
        layout.committed as u32,
        layout.length as u32,
        MEM_COMMIT,
        PAGE_READWRITE,
    )
    .and_then(|_| {
        if !layout.guard {
            return Ok(0);
        }
        let (mut at, mut length) = (layout.committed as u32, PAGE);
        // SAFETY: the guard page of a stack just reserved, which nothing references yet.
        unsafe {
            service::protect_virtual_memory_in(
                process,
                &mut at,
                &mut length,
                PAGE_READWRITE | PAGE_GUARD,
            )
        }
    });
    if let Err(status) = made {
        // SAFETY: the reservation just made, which nothing references.
        unsafe { service::release_virtual_memory_in(process, base) };
        return Err(status);
    }
    Ok(layout.initial_teb())
}

/// The calling process's image's SizeOfStackReserve and SizeOfStackCommit (none: zeros).
fn own_image_stack() -> (u32, u32) {
    // SAFETY: the process's image, mapped for its whole life: its headers are read in place.
    let image = unsafe { crate::loader::Mapped::new() };
    rtl::image::nt_headers(&image, sys::image_base() as u32).map_or((0, 0), |headers| {
        let optional = &headers.optional_header;
        (
            optional.size_of_stack_reserve,
            optional.size_of_stack_commit,
        )
    })
}

/// RtlCreateUserThread's work: the stack, the context, the thread; its handle and client id.
///
/// # Safety
///
/// `start` is code of `process` that takes `parameter` as RtlInitializeContext leaves it (see the
/// module notes).
unsafe fn create_user_thread(
    process: u32,
    security: usize,
    suspended: bool,
    stack: StackRequest,
    start: u32,
    parameter: u32,
) -> Result<(u32, ClientId<u32>), u32> {
    let teb = create_stack(process, stack)?;
    let (context, words) = rtl::stack::native_context(start, parameter, teb.stack_base as u32);
    let release = || {
        // SAFETY: the stack just made, which no thread runs on.
        unsafe { service::release_virtual_memory_in(process, teb.allocation_base as u32) };
    };
    // SAFETY: the new stack's top dwords, which nothing references yet.
    let written = unsafe { service::write_virtual_memory(process, context.esp, words.as_bytes()) };
    if written != STATUS_SUCCESS {
        release();
        return Err(written);
    }
    // SAFETY: the start address and its parameter are the caller's (the function's contract), the
    // stack the one just made.
    let created =
        unsafe { service::create_thread(process, &unnamed(security), &context, &teb, suspended) };
    created.inspect_err(|_| release())
}

/// RtlCreateUserThread(Process, ThreadSecurityDescriptor, CreateSuspended, StackZeroBits,
/// MaximumStackSize, CommittedStackSize, StartAddress, Parameter, Thread, ClientId): a thread of
/// the process at `start`, `parameter` its one argument (see the module notes), suspended when
/// asked; its handle into `thread` (closed when null) and its client id into `client_id` (when
/// given). The failing service's status otherwise.
///
/// # Safety
///
/// `start` is code of the process that takes the parameter as RtlInitializeContext leaves it and
/// never returns (a native thread ends with NtTerminateThread); `thread` and `client_id` are null
/// or writable; the descriptor is null or a security descriptor.
#[allow(clippy::too_many_arguments)]
#[unsafe(export_name = "f2k_export_RtlCreateUserThread")]
pub unsafe extern "system" fn rtl_create_user_thread(
    process: u32,
    security: usize,
    suspended: u32,
    zero_bits: u32,
    reserve: u32,
    commit: u32,
    start: u32,
    parameter: u32,
    thread: *mut u32,
    client_id: *mut ClientId<u32>,
) -> u32 {
    // SAFETY: the caller's out parameters, when given (the function's contract).
    let thread_out = unsafe { Out::optional(thread) };
    // SAFETY: as above.
    let id_out = unsafe { Out::optional(client_id) };
    let stack = StackRequest {
        zero_bits,
        reserve,
        commit,
    };
    // SAFETY: the caller's start address and parameter (the function's contract).
    let created = unsafe {
        create_user_thread(
            process,
            security,
            suspended & 0xFF != 0,
            stack,
            start,
            parameter,
        )
    };
    let (handle, id) = match created {
        Ok(made) => made,
        Err(status) => return status,
    };
    match thread_out {
        Some(mut out) => out.set(handle),
        None => {
            service::close(handle);
        }
    }
    if let Some(mut out) = id_out {
        out.set(id);
    }
    STATUS_SUCCESS
}
