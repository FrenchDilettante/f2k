//! The calls a native program makes of the system as a whole, wrapped safely: a privilege of its
//! token enabled (RtlAdjustPrivilege), the processors' count and identity and the memory's size
//! (NtQuerySystemInformation's SystemBasicInformation and SystemProcessorInformation), the commit
//! limit (SystemPerformanceInformation), a paging file created (NtCreatePagingFile), and its own
//! environment set and expanded through (RtlSetEnvironmentVariable and
//! RtlExpandEnvironmentStrings_U on the process's block, `crate::Startup`'s methods).

use crate::sys::{checked, Status, UnicodeString};

/// SeCreatePermanentPrivilege: what OBJ_PERMANENT asks of its creator.
pub const SE_CREATE_PERMANENT_PRIVILEGE: u32 = 16;

/// SeCreatePagefilePrivilege: what NtCreatePagingFile asks of its caller.
pub const SE_CREATE_PAGEFILE_PRIVILEGE: u32 = 15;

/// The information classes: SystemBasicInformation, SystemProcessorInformation and
/// SystemPerformanceInformation.
const BASIC: u32 = 0;
const PROCESSOR: u32 = 1;
const PERFORMANCE: u32 = 2;

/// SYSTEM_BASIC_INFORMATION's size, and PageSize's, NumberOfPhysicalPages' and
/// NumberOfProcessors' offsets in it.
const BASIC_SIZE: usize = 44;
const PAGE_SIZE: usize = 8;
const NUMBER_OF_PHYSICAL_PAGES: usize = 12;
const NUMBER_OF_PROCESSORS: usize = 40;

/// SYSTEM_PERFORMANCE_INFORMATION's size (Windows 2000's), and CommitLimit's offset in it.
const PERFORMANCE_SIZE: usize = 312;
const COMMIT_LIMIT: usize = 52;

/// SYSTEM_PROCESSOR_INFORMATION (12 bytes): the processors' architecture, level and revision.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ProcessorInformation {
    pub architecture: u16,
    pub level: u16,
    pub revision: u16,
    pub reserved: u16,
    pub feature_bits: u32,
}

const _: () = assert!(core::mem::size_of::<ProcessorInformation>() == 12);

/// The output UNICODE_STRING RtlExpandEnvironmentStrings_U fills.
#[repr(C)]
struct Destination {
    length: u16,
    maximum_length: u16,
    buffer: *mut u16,
}

#[link(name = "ntdll", kind = "raw-dylib", import_name_type = "undecorated")]
unsafe extern "system" {
    fn RtlAdjustPrivilege(privilege: u32, enable: u8, client: u8, was_enabled: *mut u8) -> Status;
    fn NtQuerySystemInformation(
        class: u32,
        information: *mut u8,
        length: u32,
        returned: *mut u32,
    ) -> Status;
    fn NtCreatePagingFile(
        name: *const UnicodeString,
        minimum: *const i64,
        maximum: *const i64,
        priority: u32,
    ) -> Status;
    fn RtlSetEnvironmentVariable(
        environment: *mut *mut u16,
        name: *const UnicodeString,
        value: *const UnicodeString,
    ) -> Status;
    fn RtlExpandEnvironmentStrings_U(
        environment: *mut u16,
        source: *const UnicodeString,
        destination: *mut Destination,
        returned: *mut u32,
    ) -> Status;
}

/// RtlAdjustPrivilege on the process's token: `privilege` enabled or disabled; whether it was
/// enabled before.
pub fn adjust_privilege(privilege: u32, enable: bool) -> Result<bool, Status> {
    let mut was = 0u8;
    // SAFETY: the previous state's slot on this frame.
    checked(unsafe { RtlAdjustPrivilege(privilege, u8::from(enable), 0, &raw mut was) })?;
    Ok(was != 0)
}

/// The information class `class`'s structure, `N` bytes, read into a buffer.
fn query<const N: usize>(class: u32) -> Result<[u8; N], Status> {
    let mut information = [0u8; N];
    // SAFETY: the class's structure, of its size, on this frame; no returned length asked.
    checked(unsafe {
        NtQuerySystemInformation(
            class,
            information.as_mut_ptr(),
            N as u32,
            core::ptr::null_mut(),
        )
    })?;
    Ok(information)
}

/// The little-endian word at `at` of `bytes`.
fn word(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

/// How many processors the system runs (SYSTEM_BASIC_INFORMATION's NumberOfProcessors).
pub fn processor_count() -> Result<u8, Status> {
    Ok(query::<BASIC_SIZE>(BASIC)?[NUMBER_OF_PROCESSORS])
}

/// The machine's memory, in bytes (SYSTEM_BASIC_INFORMATION's NumberOfPhysicalPages of PageSize).
pub fn physical_memory() -> Result<u64, Status> {
    let basic = query::<BASIC_SIZE>(BASIC)?;
    Ok(u64::from(word(&basic, NUMBER_OF_PHYSICAL_PAGES)) * u64::from(word(&basic, PAGE_SIZE)))
}

/// The system's commit limit, in pages (SYSTEM_PERFORMANCE_INFORMATION's CommitLimit).
pub fn commit_limit() -> Result<u32, Status> {
    Ok(word(&query::<PERFORMANCE_SIZE>(PERFORMANCE)?, COMMIT_LIMIT))
}

/// NtCreatePagingFile: the paging file `name` (an NT path) made at `minimum` bytes, growing to
/// `maximum`, priority 0.
pub fn create_paging_file(name: &[u16], minimum: u64, maximum: u64) -> Result<(), Status> {
    let name = UnicodeString::of(name)?;
    let (minimum, maximum) = (minimum as i64, maximum as i64);
    // SAFETY: the name borrowed for the call; the two sizes on this frame.
    checked(unsafe {
        NtCreatePagingFile(&raw const name, &raw const minimum, &raw const maximum, 0)
    })
}

/// The processors' architecture, level and revision (SYSTEM_PROCESSOR_INFORMATION).
pub fn processor_information() -> Result<ProcessorInformation, Status> {
    let mut information = ProcessorInformation::default();
    // SAFETY: the class's structure, of its size, on this frame; no returned length asked.
    checked(unsafe {
        NtQuerySystemInformation(
            PROCESSOR,
            (&raw mut information).cast(),
            core::mem::size_of::<ProcessorInformation>() as u32,
            core::ptr::null_mut(),
        )
    })?;
    Ok(information)
}

/// RtlSetEnvironmentVariable on the process's own environment: `name` set to `value`. The block
/// may move (ntdll grows it), so nothing read of it may be held across ([`crate::Startup`]'s
/// borrow sees to it).
pub(crate) fn set_variable(name: &[u16], value: &[u16]) -> Result<(), Status> {
    let name = UnicodeString::of(name)?;
    let value = UnicodeString::of(value)?;
    // SAFETY: the process's own environment (a null block pointer), the two strings borrowed for
    // the call.
    checked(unsafe {
        RtlSetEnvironmentVariable(core::ptr::null_mut(), &raw const name, &raw const value)
    })
}

/// RtlExpandEnvironmentStrings_U through the process's own environment: `source`'s `%NAME%`
/// references expanded into `out`, the expansion's units (its terminator left out).
pub(crate) fn expand<'o>(source: &[u16], out: &'o mut [u16]) -> Result<&'o [u16], Status> {
    let source = UnicodeString::of(source)?;
    let room = u16::try_from(2 * out.len()).unwrap_or(u16::MAX & !1);
    let mut destination = Destination {
        length: 0,
        maximum_length: room,
        buffer: out.as_mut_ptr(),
    };
    // SAFETY: the process's environment (null); the source borrowed for the call; the
    // destination's buffer is `out`, of its MaximumLength or less; no returned length asked.
    checked(unsafe {
        RtlExpandEnvironmentStrings_U(
            core::ptr::null_mut(),
            &raw const source,
            &raw mut destination,
            core::ptr::null_mut(),
        )
    })?;
    let length = (usize::from(destination.length) / 2).min(out.len());
    Ok(&out[..length])
}
