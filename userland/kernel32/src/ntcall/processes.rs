//! Processes: their creation, their information and their end, and the companions of
//! CreateProcess (image file execution options, the process parameters block).

use core::mem::size_of;

use rtl::nt::access::PROCESS_ALL_ACCESS;
use rtl::pod::Pod;

use super::seam::{checked, pointer, written, NtStatus};
use crate::nt::{self, ClientId, ObjectAttributes, ProcessParameters, UnicodeString};

/// PROCESS_BASIC_INFORMATION (24 bytes): a process's exit status (STILL_ACTIVE while it runs), its
/// PEB's address, its affinity, its base priority, its id and its parent's.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ProcessBasicInformation {
    pub exit_status: u32,
    pub peb_base_address: u32,
    pub affinity_mask: u32,
    pub base_priority: i32,
    pub unique_process_id: u32,
    pub inherited_from_unique_process_id: u32,
}

const _: () = assert!(size_of::<ProcessBasicInformation>() == 24);

// SAFETY: integers, without padding.
unsafe impl Pod for ProcessBasicInformation {}

/// NtCreateProcess: a process of the image section, its parent `parent`, the parent's inheritable
/// handles copied when `inherit_handles`; no debug or exception port. The process's handle (with
/// PROCESS_ALL_ACCESS, as CreateProcess's).
pub fn create_process(
    attributes: Option<&ObjectAttributes>,
    parent: u32,
    inherit_handles: bool,
    section: u32,
) -> Result<u32, NtStatus> {
    // SAFETY: ntdll's export, over the local and the attributes.
    written(|process| unsafe {
        nt::NtCreateProcess(
            process,
            PROCESS_ALL_ACCESS,
            pointer(attributes),
            parent,
            u32::from(inherit_handles),
            section,
            0,
            0,
        )
    })
}

/// NtOpenProcess: a handle with `access` to the process the client id names.
pub fn open_process(
    access: u32,
    attributes: &ObjectAttributes,
    client_id: &ClientId,
) -> Result<u32, NtStatus> {
    // SAFETY: ntdll's export, over the local and the structures.
    written(|process| unsafe { nt::NtOpenProcess(process, access, attributes, client_id) })
}

/// NtOpenThread: a handle with `access` to the thread the client id names.
pub fn open_thread(
    access: u32,
    attributes: &ObjectAttributes,
    client_id: &ClientId,
) -> Result<u32, NtStatus> {
    // SAFETY: ntdll's export, over the local and the structures.
    written(|thread| unsafe { nt::NtOpenThread(thread, access, attributes, client_id) })
}

/// NtQueryInformationProcess: the class's value into `out`, as long as it is.
pub fn query_information_process(process: u32, class: u32, out: &mut [u8]) -> Result<(), NtStatus> {
    // SAFETY: ntdll's export, into the buffer of its length.
    checked(unsafe {
        nt::NtQueryInformationProcess(
            process,
            class,
            out.as_mut_ptr(),
            out.len() as u32,
            core::ptr::null_mut(),
        )
    })
}

/// ProcessBasicInformation, NtQueryInformationProcess's class 0.
const PROCESS_BASIC_INFORMATION: u32 = 0;

/// A process's basic information (NtQueryInformationProcess, ProcessBasicInformation).
pub fn basic_information(process: u32) -> Result<ProcessBasicInformation, NtStatus> {
    let mut information = ProcessBasicInformation::default();
    query_information_process(
        process,
        PROCESS_BASIC_INFORMATION,
        information.as_bytes_mut(),
    )?;
    Ok(information)
}

/// NtSetInformationProcess: the class's value from `value`.
pub fn set_information_process(process: u32, class: u32, value: &[u8]) -> Result<(), NtStatus> {
    // SAFETY: ntdll's export, from the buffer of its length.
    checked(unsafe {
        nt::NtSetInformationProcess(process, class, value.as_ptr(), value.len() as u32)
    })
}

/// NtQueryInformationProcess: the class's value, a `T` of the class's size.
pub fn query_process<T: Pod>(process: u32, class: u32) -> Result<T, NtStatus> {
    let mut value = T::zeroed();
    query_information_process(process, class, value.as_bytes_mut())?;
    Ok(value)
}

/// NtSetInformationProcess: the class's value set from `value`, a `T` of the class's size.
pub fn set_process<T: Pod>(process: u32, class: u32, value: &T) -> Result<(), NtStatus> {
    set_information_process(process, class, value.as_bytes())
}

/// PROCESS_PRIORITY_CLASS (ProcessPriorityClass, 2 bytes): whether the process is the foreground
/// one (a BOOLEAN), and its class (PROCESS_PRIORITY_CLASS_*).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PriorityClass {
    pub foreground: u8,
    pub class: u8,
}

const _: () = assert!(size_of::<PriorityClass>() == 2);

// SAFETY: integers, without padding.
unsafe impl Pod for PriorityClass {}

/// NtTerminateProcess: the process the handle names ended with the status (the calling one's
/// does not return). A null handle names the calling process's other threads, ended while the
/// caller goes on (ExitProcess's first step).
pub fn terminate_process(process: u32, status: NtStatus) -> Result<(), NtStatus> {
    // SAFETY: ntdll's export, over plain values. A thread ended runs no more of its frames, and
    // nothing in kernel32 borrows from another thread's stack.
    checked(unsafe { nt::NtTerminateProcess(process, status) })
}

/// REG_SZ: the option's text.
const REG_SZ: u32 = 1;

/// LdrQueryImageFileExecutionOptions: the text option `option` (NUL-terminated) of the image at
/// `image_path` into `buffer`; the bytes it took.
pub fn image_file_execution_option(
    image_path: &[u16],
    option: &[u16],
    buffer: &mut [u8],
) -> Result<u32, NtStatus> {
    debug_assert_eq!(
        option.last(),
        Some(&0),
        "the option's name is NUL-terminated"
    );
    let image = UnicodeString::from_units(image_path).ok_or(rtl::status::STATUS_NAME_TOO_LONG)?;
    // SAFETY: ntdll's export, over the strings and into the buffer of its length.
    written(|returned| unsafe {
        nt::LdrQueryImageFileExecutionOptions(
            &raw const image,
            option.as_ptr(),
            REG_SZ,
            buffer.as_mut_ptr(),
            buffer.len() as u32,
            returned,
        )
    })
}

/// What a new process parameters block holds. The current directory's none is the caller's own;
/// the environment is an address in the process the block is for; the C runtime's data none is no
/// buffer.
pub struct ParameterStrings<'a> {
    pub image_path_name: &'a [u16],
    pub dll_path: &'a [u16],
    pub current_directory: Option<&'a [u16]>,
    pub command_line: &'a [u16],
    pub environment: usize,
    pub window_title: Option<&'a [u16]>,
    pub desktop_info: Option<&'a [u16]>,
    pub shell_info: Option<&'a [u16]>,
    pub runtime_data: Option<&'a [u8]>,
}

/// A process parameters block RtlCreateProcessParameters made, denormalized: freed
/// (RtlDestroyProcessParameters) when dropped.
pub struct ParametersBlock(*mut ProcessParameters);

impl ParametersBlock {
    /// The block's structure.
    pub fn header(&self) -> &ProcessParameters {
        // SAFETY: ntdll's block, the structure at its start, ours until it is destroyed.
        unsafe { &*self.0 }
    }

    /// The block's structure, writable.
    pub fn header_mut(&mut self) -> &mut ProcessParameters {
        // SAFETY: as above.
        unsafe { &mut *self.0 }
    }

    /// The strings' room after the structure, to the block's length.
    pub fn strings(&self) -> &[u8] {
        let header = size_of::<ProcessParameters>();
        let length = (self.header().length as usize).saturating_sub(header);
        let strings = self.0.cast::<u8>().wrapping_add(header);
        // SAFETY: the block holds its Length bytes, the structure's first, then the strings'.
        unsafe { core::slice::from_raw_parts(strings, length) }
    }
}

impl Drop for ParametersBlock {
    fn drop(&mut self) {
        // SAFETY: ntdll's export, over the block it made.
        unsafe { nt::RtlDestroyProcessParameters(self.0) };
    }
}

/// RtlCreateProcessParameters: a new block of the strings. A string past a UNICODE_STRING's room
/// is STATUS_NAME_TOO_LONG.
pub fn create_process_parameters(strings: &ParameterStrings) -> Result<ParametersBlock, NtStatus> {
    const TOO_LONG: NtStatus = rtl::status::STATUS_NAME_TOO_LONG;
    let required = |units: &[u16]| UnicodeString::from_units(units).ok_or(TOO_LONG);
    let optional = |units: Option<&[u16]>| units.map(required).transpose();
    let image_path_name = required(strings.image_path_name)?;
    let dll_path = required(strings.dll_path)?;
    let current_directory = optional(strings.current_directory)?;
    let command_line = required(strings.command_line)?;
    let window_title = optional(strings.window_title)?;
    let desktop_info = optional(strings.desktop_info)?;
    let shell_info = optional(strings.shell_info)?;
    let runtime_data = strings
        .runtime_data
        .map(|bytes| {
            let length = u16::try_from(bytes.len()).map_err(|_| TOO_LONG)?;
            Ok::<_, NtStatus>(UnicodeString {
                length,
                maximum_length: length,
                buffer: bytes.as_ptr().cast_mut().cast(),
            })
        })
        .transpose()?;
    let mut block = core::ptr::null_mut();
    // SAFETY: ntdll's export, over the strings above (each over its slice, read only) and the
    // local slot.
    checked(unsafe {
        nt::RtlCreateProcessParameters(
            &raw mut block,
            &raw const image_path_name,
            &raw const dll_path,
            pointer(current_directory.as_ref()),
            &raw const command_line,
            strings.environment,
            pointer(window_title.as_ref()),
            pointer(desktop_info.as_ref()),
            pointer(shell_info.as_ref()),
            pointer(runtime_data.as_ref()),
        )
    })?;
    Ok(ParametersBlock(block))
}
