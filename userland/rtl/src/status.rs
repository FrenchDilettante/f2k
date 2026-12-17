//! NTSTATUS values and their Win32 errors: RtlNtStatusToDosError's mapping, which kernel32 reports
//! every failed Nt* call through (BaseSetLastNTError), as Windows 2000's does.
//!
//! The mapping, as ntdll's: a success status (zero) and a customer status (bit 29 set) are their
//! own answer; a 0xD... status is the 0xC... one; the Win32-facility statuses (0xC001xxxx,
//! 0x8007xxxx, 0xC007xxxx) carry the Win32 error in their low word; anything else is looked up in
//! the [`table`](crate::status_table), ERROR_MR_MID_NOT_FOUND (317) when it has no entry. The
//! table is Wine's, which follows later Windows releases: where a capture shows Windows 2000
//! answering otherwise, `WINDOWS_2000` holds its answer.

use crate::status_table::{ERRORS, RANGES};
use crate::winerror::ERROR_MR_MID_NOT_FOUND;

/// An NTSTATUS value, as the NT interfaces carry it: a 32-bit code whose top two bits are its
/// severity (success, informational, warning, error), bit 29 the customer flag, the next twelve
/// bits the facility and the low word the code.
#[repr(transparent)]
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct NtStatus(pub u32);

/// An NTSTATUS's severity, its top two bits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Severity {
    Success = 0,
    Informational = 1,
    Warning = 2,
    Error = 3,
}

impl NtStatus {
    /// The severity bits.
    pub const fn severity(self) -> Severity {
        match self.0 >> 30 {
            0 => Severity::Success,
            1 => Severity::Informational,
            2 => Severity::Warning,
            _ => Severity::Error,
        }
    }

    /// NT_SUCCESS: a success or informational status (the value non-negative as a signed one).
    pub const fn is_success(self) -> bool {
        (self.0 as i32) >= 0
    }

    /// The status as a service's answer, by NT_SUCCESS: `Ok` for a success or informational
    /// status, the status itself the `Err` of a warning or an error. The warnings the system DLLs'
    /// services give are partial answers their callers handle as failures (STATUS_BUFFER_OVERFLOW
    /// from a query, a string conversion cut short).
    pub const fn ok(self) -> Result<(), NtStatus> {
        if self.is_success() {
            Ok(())
        } else {
            Err(self)
        }
    }

    /// NT_INFORMATION: an informational status.
    pub const fn is_information(self) -> bool {
        self.0 >> 30 == 1
    }

    /// NT_WARNING: a warning status.
    pub const fn is_warning(self) -> bool {
        self.0 >> 30 == 2
    }

    /// NT_ERROR: an error status.
    pub const fn is_error(self) -> bool {
        self.0 >> 30 == 3
    }

    /// The error status of FACILITY_NTWIN32 (0xC007xxxx) that carries the Win32 error `error` in
    /// its low word, which [`dos_error`] answers as is: how a service whose decision is a Win32
    /// error with no NTSTATUS of its own (win32k's, as Windows 2000's sets the thread's last error
    /// itself) hands that error to its DLL exactly.
    pub const fn from_win32(error: u32) -> Self {
        NtStatus(0xC007_0000 | (error & 0xFFFF))
    }
}

/// A status prints as its hexadecimal value, the form the documentation lists it in.
impl core::fmt::Debug for NtStatus {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "NtStatus({:#010x})", self.0)
    }
}

pub const STATUS_SUCCESS: u32 = 0;
pub const STATUS_ABANDONED: u32 = 0x0000_0080;
pub const STATUS_USER_APC: u32 = 0x0000_00C0;
pub const STATUS_KERNEL_APC: u32 = 0x0000_0100;
pub const STATUS_ALERTED: u32 = 0x0000_0101;
pub const STATUS_TIMEOUT: u32 = 0x0000_0102;
pub const STATUS_PENDING: u32 = 0x0000_0103;
pub const STATUS_MORE_ENTRIES: u32 = 0x0000_0105;
pub const STATUS_NOT_ALL_ASSIGNED: u32 = 0x0000_0106;
pub const STATUS_OBJECT_NAME_EXISTS: u32 = 0x4000_0000;
pub const STATUS_IMAGE_NOT_AT_BASE: u32 = 0x4000_0003;
pub const STATUS_NO_YIELD_PERFORMED: u32 = 0x4000_0024;
pub const STATUS_TIMER_RESUME_IGNORED: u32 = 0x4000_0025;
/// A debugger's print (OutputDebugString raises it).
pub const DBG_PRINTEXCEPTION_C: u32 = 0x4001_0006;
pub const STATUS_BUFFER_OVERFLOW: u32 = 0x8000_0005;
pub const STATUS_NO_MORE_FILES: u32 = 0x8000_0006;
pub const STATUS_PARTIAL_COPY: u32 = 0x8000_000D;
pub const STATUS_NO_MORE_ENTRIES: u32 = 0x8000_001A;
pub const STATUS_UNSUCCESSFUL: u32 = 0xC000_0001;
pub const STATUS_NOT_IMPLEMENTED: u32 = 0xC000_0002;
pub const STATUS_INVALID_INFO_CLASS: u32 = 0xC000_0003;
pub const STATUS_INFO_LENGTH_MISMATCH: u32 = 0xC000_0004;
pub const STATUS_ACCESS_VIOLATION: u32 = 0xC000_0005;
pub const STATUS_INVALID_HANDLE: u32 = 0xC000_0008;
pub const STATUS_INVALID_CID: u32 = 0xC000_000B;
pub const STATUS_INVALID_PARAMETER: u32 = 0xC000_000D;
pub const STATUS_NO_SUCH_DEVICE: u32 = 0xC000_000E;
pub const STATUS_NO_SUCH_FILE: u32 = 0xC000_000F;
pub const STATUS_INVALID_DEVICE_REQUEST: u32 = 0xC000_0010;
pub const STATUS_END_OF_FILE: u32 = 0xC000_0011;
pub const STATUS_NO_MEDIA_IN_DEVICE: u32 = 0xC000_0013;
pub const STATUS_MORE_PROCESSING_REQUIRED: u32 = 0xC000_0016;
pub const STATUS_NO_MEMORY: u32 = 0xC000_0017;
pub const STATUS_CONFLICTING_ADDRESSES: u32 = 0xC000_0018;
pub const STATUS_NOT_MAPPED_VIEW: u32 = 0xC000_0019;
pub const STATUS_INVALID_VIEW_SIZE: u32 = 0xC000_001F;
pub const STATUS_INVALID_FILE_FOR_SECTION: u32 = 0xC000_0020;
pub const STATUS_ALREADY_COMMITTED: u32 = 0xC000_0021;
pub const STATUS_ACCESS_DENIED: u32 = 0xC000_0022;
pub const STATUS_BUFFER_TOO_SMALL: u32 = 0xC000_0023;
pub const STATUS_OBJECT_TYPE_MISMATCH: u32 = 0xC000_0024;
/// The exception dispatcher's own: a continue from a noncontinuable exception, a handler's
/// unknown disposition, an unwind's code, a record off the stack, an unwind target off it.
pub const STATUS_NONCONTINUABLE_EXCEPTION: u32 = 0xC000_0025;
pub const STATUS_INVALID_DISPOSITION: u32 = 0xC000_0026;
pub const STATUS_UNWIND: u32 = 0xC000_0027;
pub const STATUS_BAD_STACK: u32 = 0xC000_0028;
pub const STATUS_INVALID_UNWIND_TARGET: u32 = 0xC000_0029;
/// The exception codes the processor's traps raise (winbase.h's EXCEPTION_* codes are these,
/// [`crate::seh`] has them under those names).
pub const STATUS_GUARD_PAGE_VIOLATION: u32 = 0x8000_0001;
pub const STATUS_DATATYPE_MISALIGNMENT: u32 = 0x8000_0002;
pub const STATUS_BREAKPOINT: u32 = 0x8000_0003;
pub const STATUS_SINGLE_STEP: u32 = 0x8000_0004;
pub const STATUS_ILLEGAL_INSTRUCTION: u32 = 0xC000_001D;
pub const STATUS_ARRAY_BOUNDS_EXCEEDED: u32 = 0xC000_008C;
pub const STATUS_FLOAT_INVALID_OPERATION: u32 = 0xC000_0090;
pub const STATUS_INTEGER_DIVIDE_BY_ZERO: u32 = 0xC000_0094;
pub const STATUS_INTEGER_OVERFLOW: u32 = 0xC000_0095;
pub const STATUS_PRIVILEGED_INSTRUCTION: u32 = 0xC000_0096;
pub const STATUS_FLOAT_MULTIPLE_TRAPS: u32 = 0xC000_02B5;
pub const STATUS_NOT_COMMITTED: u32 = 0xC000_002D;
pub const STATUS_INVALID_PARAMETER_MIX: u32 = 0xC000_0030;
/// A message longer than its port carries (LPC's).
pub const STATUS_PORT_MESSAGE_TOO_LONG: u32 = 0xC000_002F;
pub const STATUS_OBJECT_NAME_INVALID: u32 = 0xC000_0033;
pub const STATUS_OBJECT_NAME_NOT_FOUND: u32 = 0xC000_0034;
pub const STATUS_OBJECT_NAME_COLLISION: u32 = 0xC000_0035;
/// A port whose connection is cut, or whose queue is destroyed (LPC's).
pub const STATUS_PORT_DISCONNECTED: u32 = 0xC000_0037;
/// A reply (or an accept) naming a message its client does not wait on (LPC's).
pub const STATUS_REPLY_MESSAGE_MISMATCH: u32 = 0xC000_021F;
/// A secure connect's server is not the user it required (LPC's).
pub const STATUS_SERVER_SID_MISMATCH: u32 = 0xC000_02A0;
pub const STATUS_OBJECT_PATH_NOT_FOUND: u32 = 0xC000_003A;
pub const STATUS_OBJECT_PATH_SYNTAX_BAD: u32 = 0xC000_003B;
pub const STATUS_SECTION_TOO_BIG: u32 = 0xC000_0040;
/// A connection request the server refused (LPC's).
pub const STATUS_PORT_CONNECTION_REFUSED: u32 = 0xC000_0041;
/// A port handle of the wrong kind for the call (LPC's: NtCompleteConnectPort on a port that is
/// not a server communication port).
pub const STATUS_INVALID_PORT_HANDLE: u32 = 0xC000_0042;
pub const STATUS_SHARING_VIOLATION: u32 = 0xC000_0043;
pub const STATUS_INVALID_PAGE_PROTECTION: u32 = 0xC000_0045;
pub const STATUS_MUTANT_NOT_OWNED: u32 = 0xC000_0046;
pub const STATUS_SEMAPHORE_LIMIT_EXCEEDED: u32 = 0xC000_0047;
pub const STATUS_SECTION_NOT_IMAGE: u32 = 0xC000_0049;
pub const STATUS_SUSPEND_COUNT_EXCEEDED: u32 = 0xC000_004A;
pub const STATUS_THREAD_IS_TERMINATING: u32 = 0xC000_004B;
pub const STATUS_REVISION_MISMATCH: u32 = 0xC000_0059;
pub const STATUS_SECTION_PROTECTION: u32 = 0xC000_004E;
pub const STATUS_FILE_LOCK_CONFLICT: u32 = 0xC000_0054;
pub const STATUS_LOCK_NOT_GRANTED: u32 = 0xC000_0055;
pub const STATUS_DELETE_PENDING: u32 = 0xC000_0056;
pub const STATUS_PRIVILEGE_NOT_HELD: u32 = 0xC000_0061;
pub const STATUS_INVALID_IMAGE_FORMAT: u32 = 0xC000_007B;
/// A thread that is not impersonating has no token to open (NtOpenThreadToken; the Win32
/// ERROR_NO_TOKEN).
pub const STATUS_NO_TOKEN: u32 = 0xC000_007C;
pub const STATUS_RANGE_NOT_LOCKED: u32 = 0xC000_007E;
pub const STATUS_DISK_FULL: u32 = 0xC000_007F;
/// A paging file past the system's number of them (NtCreatePagingFile).
pub const STATUS_TOO_MANY_PAGING_FILES: u32 = 0xC000_0097;
/// A resource that is not there: no resource directory (or a data entry where a table should be,
/// or the reverse), no such type, no such name, no such language; a message table without the
/// identifier.
pub const STATUS_RESOURCE_DATA_NOT_FOUND: u32 = 0xC000_0089;
pub const STATUS_RESOURCE_TYPE_NOT_FOUND: u32 = 0xC000_008A;
pub const STATUS_RESOURCE_NAME_NOT_FOUND: u32 = 0xC000_008B;
pub const STATUS_RESOURCE_LANG_NOT_FOUND: u32 = 0xC000_0204;
pub const STATUS_MESSAGE_NOT_FOUND: u32 = 0xC000_0109;
pub const STATUS_INSUFFICIENT_RESOURCES: u32 = 0xC000_009A;
pub const STATUS_DEVICE_DATA_ERROR: u32 = 0xC000_009C;
pub const STATUS_FREE_VM_NOT_AT_BASE: u32 = 0xC000_009F;
pub const STATUS_MEMORY_NOT_ALLOCATED: u32 = 0xC000_00A0;
pub const STATUS_MEDIA_WRITE_PROTECTED: u32 = 0xC000_00A2;
pub const STATUS_DEVICE_NOT_READY: u32 = 0xC000_00A3;
/// The named-pipe file system's: an open of an instance another client holds; a peek on a pipe no
/// client has opened; a second call waiting through one end; a write once the reading end is
/// closed; a call on a server end no client has opened; a read past what the closed writing end
/// left, or a write the reading end's close ended.
pub const STATUS_PIPE_NOT_AVAILABLE: u32 = 0xC000_00AC;
pub const STATUS_INVALID_PIPE_STATE: u32 = 0xC000_00AD;
pub const STATUS_PIPE_BUSY: u32 = 0xC000_00AE;
/// The answer to an API number no csrss server serves.
pub const STATUS_ILLEGAL_FUNCTION: u32 = 0xC000_00AF;
pub const STATUS_PIPE_CLOSING: u32 = 0xC000_00B1;
pub const STATUS_PIPE_LISTENING: u32 = 0xC000_00B3;
pub const STATUS_IO_TIMEOUT: u32 = 0xC000_00B5;
pub const STATUS_FILE_IS_A_DIRECTORY: u32 = 0xC000_00BA;
pub const STATUS_NOT_SUPPORTED: u32 = 0xC000_00BB;
pub const STATUS_NOT_SAME_DEVICE: u32 = 0xC000_00D4;
pub const STATUS_CANT_TERMINATE_SELF: u32 = 0xC000_00DB;
pub const STATUS_INVALID_USER_BUFFER: u32 = 0xC000_00E8;
pub const STATUS_INVALID_PARAMETER_1: u32 = 0xC000_00EF;
pub const STATUS_INVALID_PARAMETER_2: u32 = 0xC000_00F0;
pub const STATUS_INVALID_PARAMETER_3: u32 = 0xC000_00F1;
pub const STATUS_INVALID_PARAMETER_4: u32 = 0xC000_00F2;
pub const STATUS_INVALID_PARAMETER_5: u32 = 0xC000_00F3;
pub const STATUS_INVALID_PARAMETER_6: u32 = 0xC000_00F4;
pub const STATUS_INVALID_PARAMETER_8: u32 = 0xC000_00F6;
pub const STATUS_INVALID_PARAMETER_9: u32 = 0xC000_00F7;
/// A kernel stack with no room left: a user-mode callback refused for want of it.
pub const STATUS_STACK_OVERFLOW: u32 = 0xC000_00FD;
pub const STATUS_VARIABLE_NOT_FOUND: u32 = 0xC000_0100;
pub const STATUS_DIRECTORY_NOT_EMPTY: u32 = 0xC000_0101;
pub const STATUS_FILE_CORRUPT_ERROR: u32 = 0xC000_0102;
pub const STATUS_NOT_A_DIRECTORY: u32 = 0xC000_0103;
pub const STATUS_NAME_TOO_LONG: u32 = 0xC000_0106;
pub const STATUS_PROCESS_IS_TERMINATING: u32 = 0xC000_010A;
pub const STATUS_IMAGE_ALREADY_LOADED: u32 = 0xC000_010E;
pub const STATUS_INVALID_IMAGE_NE_FORMAT: u32 = 0xC000_011B;
pub const STATUS_MAPPED_FILE_SIZE_ZERO: u32 = 0xC000_011E;
pub const STATUS_TOO_MANY_OPENED_FILES: u32 = 0xC000_011F;
pub const STATUS_CANCELLED: u32 = 0xC000_0120;
pub const STATUS_CANNOT_DELETE: u32 = 0xC000_0121;
/// A commit charge past the commit limit.
pub const STATUS_COMMITMENT_LIMIT: u32 = 0xC000_012D;
pub const STATUS_INVALID_IMAGE_LE_FORMAT: u32 = 0xC000_012E;
pub const STATUS_INVALID_IMAGE_NOT_MZ: u32 = 0xC000_012F;
pub const STATUS_INVALID_IMAGE_PROTECT: u32 = 0xC000_0130;
pub const STATUS_INVALID_IMAGE_WIN_16: u32 = 0xC000_0131;
pub const STATUS_PIPE_BROKEN: u32 = 0xC000_014B;
pub const STATUS_UNRECOGNIZED_VOLUME: u32 = 0xC000_014F;
pub const STATUS_KEY_DELETED: u32 = 0xC000_017C;
pub const STATUS_CHILD_MUST_BE_VOLATILE: u32 = 0xC000_0181;
pub const STATUS_IO_DEVICE_ERROR: u32 = 0xC000_0185;
/// A write to a volume once it was shut down (dismounted, in the status's own words).
pub const STATUS_TOO_LATE: u32 = 0xC000_0189;
/// A required subsystem process ended: the stop code 0xC000021A shares its value.
pub const STATUS_SYSTEM_PROCESS_TERMINATED: u32 = 0xC000_021A;
pub const STATUS_MAPPED_ALIGNMENT: u32 = 0xC000_0220;
pub const STATUS_HANDLE_NOT_CLOSABLE: u32 = 0xC000_0235;
pub const STATUS_USER_MAPPED_FILE: u32 = 0xC000_0243;
/// NtCallbackReturn with no user-mode callback outstanding.
pub const STATUS_NO_CALLBACK_ACTIVE: u32 = 0xC000_0258;
/// A driver's import its kernel modules do not export (MmLoadSystemImage's answer).
pub const STATUS_DRIVER_ENTRYPOINT_NOT_FOUND: u32 = 0xC000_0263;
/// A user-mode callback an exception unwound past: ntdll's dispatcher hands it to NtCallbackReturn,
/// which pops the callback, and its issuer gets it as the callback's status.
pub const STATUS_CALLBACK_POP_STACK: u32 = 0xC000_0423;
pub const STATUS_INVALID_SYSTEM_SERVICE: u32 = 0xC000_001C;
/// The loader's: an export name a module does not have, or a module without exports; a module the
/// process has not loaded; an ordinal a module does not export; an entry point not found; a DLL's
/// entry point answering FALSE to DLL_PROCESS_ATTACH.
pub const STATUS_PROCEDURE_NOT_FOUND: u32 = 0xC000_007A;
pub const STATUS_DLL_NOT_FOUND: u32 = 0xC000_0135;
pub const STATUS_ORDINAL_NOT_FOUND: u32 = 0xC000_0138;
pub const STATUS_ENTRYPOINT_NOT_FOUND: u32 = 0xC000_0139;
pub const STATUS_CONTROL_C_EXIT: u32 = 0xC000_013A;
pub const STATUS_DLL_INIT_FAILED: u32 = 0xC000_0142;

/// Whether a status is a success or an informational one (its severity bits below 2).
pub const fn nt_success(status: u32) -> bool {
    (status as i32) >= 0
}

/// A service's raw status as its answer: [`NtStatus::ok`], for the system DLLs' wrappers over the
/// services they import, which answer a plain `u32`.
pub const fn checked(status: u32) -> Result<(), NtStatus> {
    NtStatus(status).ok()
}

/// A service that writes one value (a handle, a count, an answer): `call` handed the place of a
/// local, its default first, as the service's out-parameter; what it wrote, or the service's
/// failure ([`checked`]'s).
pub fn written<T: Default>(call: impl FnOnce(*mut T) -> u32) -> Result<T, NtStatus> {
    let mut value = T::default();
    checked(call(&raw mut value))?;
    Ok(value)
}

/// Where Windows 2000's mapping differs from the generated table's (Wine's, after later releases),
/// as the captures show it: (the status, Windows 2000's error).
const WINDOWS_2000: [(u32, u32); 1] = [
    // STATUS_NO_SUCH_DEVICE: ERROR_FILE_NOT_FOUND, where the table answers ERROR_NO_SUCH_DEVICE
    // (433): the drvload capture's open of a device whose driver's unload is pending.
    (0xC000_000E, 2),
];

/// The Win32 error a status maps to (RtlNtStatusToDosErrorNoTeb).
// The table's element type is the generator's choice (u16 or u32, by its widest error).
#[allow(clippy::useless_conversion)]
pub fn dos_error(status: u32) -> u32 {
    if status == 0 || status & 0x2000_0000 != 0 {
        return status;
    }
    let status = if status & 0xF000_0000 == 0xD000_0000 {
        status & !0x1000_0000
    } else {
        status
    };
    if matches!(status >> 16, 0xC001 | 0x8007 | 0xC007) {
        return status & 0xFFFF;
    }
    if let Some(&(_, error)) = WINDOWS_2000.iter().find(|&&(held, _)| held == status) {
        return error;
    }
    // The runs are in status order: the last one starting at or below the status holds it, if any.
    let run = RANGES.partition_point(|&(start, _, _)| start <= status);
    match run.checked_sub(1).map(|index| RANGES[index]) {
        Some((start, count, offset)) if status - start < u32::from(count) => {
            u32::from(ERRORS[usize::from(offset) + (status - start) as usize])
        }
        _ => ERROR_MR_MID_NOT_FOUND,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The synchronization services' statuses, to the errors the sync and sched fixtures pin.
    #[test]
    fn the_synchronization_statuses_map_as_the_fixtures_pin() {
        for (status, error) in [
            (0xC000_0008, 6),    // STATUS_INVALID_HANDLE
            (0xC000_0024, 6),    // STATUS_OBJECT_TYPE_MISMATCH: a name or handle of another kind
            (0xC000_0034, 2),    // STATUS_OBJECT_NAME_NOT_FOUND: an open of a missing name
            (0xC000_0035, 183),  // STATUS_OBJECT_NAME_COLLISION
            (0xC000_0046, 288),  // STATUS_MUTANT_NOT_OWNED: ERROR_NOT_OWNER
            (0xC000_0047, 298),  // STATUS_SEMAPHORE_LIMIT_EXCEEDED: ERROR_TOO_MANY_POSTS
            (0xC000_000D, 87),   // STATUS_INVALID_PARAMETER
            (0xC000_00EF, 87),   // STATUS_INVALID_PARAMETER_1: a wait on no objects, or over 64
            (0xC000_00F1, 87),   // STATUS_INVALID_PARAMETER_3
            (0xC000_0030, 87),   // STATUS_INVALID_PARAMETER_MIX: a wait-all naming one twice
            (0xC000_009A, 1450), // STATUS_INSUFFICIENT_RESOURCES
            (0xC000_0005, 998),  // STATUS_ACCESS_VIOLATION: ERROR_NOACCESS
        ] {
            assert_eq!(dos_error(status), error, "{status:#x}");
        }
    }

    /// The statuses F2K's services return, to the errors the fixtures pin.
    #[test]
    fn the_common_statuses_map_as_on_the_platform() {
        for (status, error) in [
            (STATUS_SUCCESS, 0),
            (STATUS_TIMEOUT, 1460),
            (STATUS_PENDING, 997),
            (STATUS_UNSUCCESSFUL, 31),
            (STATUS_NOT_IMPLEMENTED, 1),
            (STATUS_ACCESS_VIOLATION, 998),
            (STATUS_INVALID_HANDLE, 6),
            (STATUS_INVALID_PARAMETER, 87),
            (STATUS_NO_MEMORY, 8),
            (STATUS_ACCESS_DENIED, 5),
            (STATUS_BUFFER_TOO_SMALL, 122),
            (STATUS_OBJECT_NAME_INVALID, 123),
            (STATUS_OBJECT_NAME_NOT_FOUND, 2),
            (STATUS_OBJECT_NAME_COLLISION, 183),
            (STATUS_OBJECT_PATH_NOT_FOUND, 3),
            (STATUS_OBJECT_PATH_SYNTAX_BAD, 161),
            (STATUS_SHARING_VIOLATION, 32),
            (STATUS_DELETE_PENDING, 5),
            (STATUS_FILE_IS_A_DIRECTORY, 5),
            (STATUS_VARIABLE_NOT_FOUND, 203),
            (STATUS_DIRECTORY_NOT_EMPTY, 145),
            (STATUS_NOT_A_DIRECTORY, 267),
            (STATUS_NAME_TOO_LONG, 206),
            (STATUS_NO_MORE_FILES, 18),
            (STATUS_BUFFER_OVERFLOW, 234),
            (STATUS_PROCEDURE_NOT_FOUND, 127),
            (STATUS_DLL_NOT_FOUND, 126),
            (STATUS_ORDINAL_NOT_FOUND, 182),
            (STATUS_ENTRYPOINT_NOT_FOUND, 127),
            (STATUS_DLL_INIT_FAILED, 1114),
        ] {
            assert_eq!(dos_error(status), error, "{status:#010x}");
        }
    }

    /// The file system services' statuses, to the errors the files and fswrite fixtures pin (and
    /// the ones they report beside those).
    #[test]
    fn the_file_statuses_map_as_the_fixtures_pin() {
        for (status, error) in [
            (STATUS_OBJECT_NAME_NOT_FOUND, 2), // a missing file
            (STATUS_NO_SUCH_FILE, 2),          // a search matching nothing
            (0xC000_000E, 2),                  // STATUS_NO_SUCH_DEVICE: an unload-pending device
            (STATUS_OBJECT_PATH_NOT_FOUND, 3), // a missing directory, a file used as one
            (STATUS_OBJECT_NAME_INVALID, 123), // a wildcard, a trailing backslash on a file
            (STATUS_NAME_TOO_LONG, 206),
            (STATUS_FILE_IS_A_DIRECTORY, 5), // DeleteFileA of a directory
            (STATUS_CANNOT_DELETE, 5),       // DeleteFileA of a read-only file
            (STATUS_ACCESS_DENIED, 5),       // write access to a read-only file
            (STATUS_DELETE_PENDING, 5),
            (STATUS_SHARING_VIOLATION, 32),
            (STATUS_FILE_LOCK_CONFLICT, 33), // a read or write into another handle's lock
            (STATUS_LOCK_NOT_GRANTED, 33),   // LockFile of a range a lock overlaps
            (STATUS_RANGE_NOT_LOCKED, 158),  // UnlockFile of a range never locked
            (STATUS_OBJECT_NAME_COLLISION, 183), /* CreateDirectoryA, MoveFileA onto an existing
                                              * name */
            (STATUS_DIRECTORY_NOT_EMPTY, 145),
            (STATUS_NOT_A_DIRECTORY, 267), // RemoveDirectoryA of a file
            (STATUS_NO_MORE_FILES, 18),
            (STATUS_END_OF_FILE, 38),
            (STATUS_ACCESS_VIOLATION, 998), // a read into a read-only buffer
            (STATUS_INVALID_DEVICE_REQUEST, 1), // a read or write of a directory
            (STATUS_USER_MAPPED_FILE, 1224),
            (STATUS_DISK_FULL, 112),
            (STATUS_TOO_MANY_OPENED_FILES, 4),
            (STATUS_NOT_SUPPORTED, 50),
            (STATUS_INVALID_INFO_CLASS, 87),
            (STATUS_INFO_LENGTH_MISMATCH, 24),
            (0xC000_0102, 1392), // STATUS_FILE_CORRUPT_ERROR
            (0xC000_0185, 1117), // STATUS_IO_DEVICE_ERROR
        ] {
            assert_eq!(dos_error(status), error, "{status:#010x}");
        }
    }

    /// The named-pipe statuses, to the errors the pipe fixture pins (109 and 232) and the ones
    /// kernel32 documents for the rest.
    #[test]
    fn the_pipe_statuses_map_as_the_fixtures_pin() {
        for (status, error) in [
            (STATUS_PIPE_BROKEN, 109),        // ERROR_BROKEN_PIPE
            (STATUS_PIPE_CLOSING, 232),       // ERROR_NO_DATA
            (STATUS_PIPE_LISTENING, 536),     // ERROR_PIPE_LISTENING
            (STATUS_PIPE_NOT_AVAILABLE, 231), // ERROR_PIPE_BUSY
            (STATUS_PIPE_BUSY, 231),
            (STATUS_INVALID_PIPE_STATE, 230), // ERROR_BAD_PIPE
            (STATUS_NOT_SAME_DEVICE, 17),     // ERROR_NOT_SAME_DEVICE
        ] {
            assert_eq!(dos_error(status), error, "{status:#010x}");
        }
    }

    #[test]
    fn the_special_cases() {
        assert_eq!(
            dos_error(0xE000_0001),
            0xE000_0001,
            "a customer status is its own answer"
        );
        assert_eq!(dos_error(0xD000_0022), 5, "0xD... is 0xC...");
        assert_eq!(
            dos_error(0xC001_0005),
            5,
            "the Win32 facility carries the error"
        );
        assert_eq!(dos_error(0x8007_0057), 87);
        assert_eq!(NtStatus::from_win32(1400), NtStatus(0xC007_0578));
        assert!(NtStatus::from_win32(1400).is_error());
        assert_eq!(dos_error(NtStatus::from_win32(1400).0), 1400);
        assert_eq!(dos_error(0xC000_7FFF), ERROR_MR_MID_NOT_FOUND);
        assert_eq!(dos_error(0x0000_0000), 0);
        assert!(nt_success(STATUS_TIMEOUT) && nt_success(STATUS_OBJECT_NAME_EXISTS));
        assert!(!nt_success(STATUS_BUFFER_OVERFLOW) && !nt_success(STATUS_ACCESS_DENIED));
    }

    /// The severity bits, and the NT_SUCCESS, NT_INFORMATION, NT_WARNING and NT_ERROR rules.
    #[test]
    fn the_severities() {
        for (status, severity, success) in [
            (STATUS_SUCCESS, Severity::Success, true),
            (STATUS_TIMEOUT, Severity::Success, true),
            (STATUS_OBJECT_NAME_EXISTS, Severity::Informational, true),
            (STATUS_NO_YIELD_PERFORMED, Severity::Informational, true),
            (STATUS_BUFFER_OVERFLOW, Severity::Warning, false),
            (STATUS_PARTIAL_COPY, Severity::Warning, false),
            (STATUS_ACCESS_DENIED, Severity::Error, false),
            (0xE000_0001, Severity::Error, false),
        ] {
            let status = NtStatus(status);
            assert_eq!(status.severity(), severity, "{status:?}");
            assert_eq!(status.is_success(), success, "{status:?}");
            assert_eq!(status.is_success(), nt_success(status.0), "{status:?}");
            assert_eq!(status.is_information(), severity == Severity::Informational);
            assert_eq!(status.is_warning(), severity == Severity::Warning);
            assert_eq!(status.is_error(), severity == Severity::Error);
        }
    }

    /// A service's answer is NT_SUCCESS's: success and information succeed, a warning
    /// (STATUS_BUFFER_OVERFLOW) and an error fail with their statuses.
    #[test]
    fn answers_succeed_by_nt_success() {
        assert_eq!(checked(STATUS_SUCCESS), Ok(()));
        assert_eq!(checked(STATUS_OBJECT_NAME_EXISTS), Ok(()));
        assert_eq!(
            checked(STATUS_BUFFER_OVERFLOW),
            Err(NtStatus(STATUS_BUFFER_OVERFLOW))
        );
        assert_eq!(
            NtStatus(STATUS_ACCESS_DENIED).ok(),
            Err(NtStatus(STATUS_ACCESS_DENIED))
        );
    }

    /// A written value is answered on a success, and the status on a failure.
    #[test]
    fn a_written_value_is_answered_on_success() {
        let write = |value: u32, status: u32| {
            written(|at: *mut u32| {
                // SAFETY: the place is the helper's local, live for the call.
                unsafe { at.write(value) };
                status
            })
        };
        assert_eq!(write(7, STATUS_SUCCESS), Ok(7));
        assert_eq!(
            write(7, STATUS_ACCESS_DENIED),
            Err(NtStatus(STATUS_ACCESS_DENIED))
        );
    }

    #[test]
    fn a_status_debugs_as_hex() {
        assert_eq!(
            format!("{:?}", NtStatus(STATUS_ACCESS_VIOLATION)),
            "NtStatus(0xc0000005)"
        );
        assert_eq!(
            format!("{:?}", NtStatus(STATUS_SUCCESS)),
            "NtStatus(0x00000000)"
        );
    }

    /// The table's runs are ordered and disjoint (the lookup's binary search relies on it).
    #[test]
    fn the_runs_are_ordered() {
        for pair in RANGES.windows(2) {
            assert!(
                pair[0].0 + u32::from(pair[0].1) <= pair[1].0,
                "{:#x}",
                pair[1].0
            );
        }
        let (_, count, offset) = RANGES[RANGES.len() - 1];
        assert_eq!(usize::from(offset) + usize::from(count), ERRORS.len());
    }
}
