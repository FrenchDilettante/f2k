//! The clocks, the system's version and its information.

use rtl::pod::Pod;

use super::seam::{checked, out_pointer, NtStatus};
use crate::edge::Out;
use crate::nt;

/// RtlTimeToTimeFields: a time's civil fields.
pub fn time_to_fields(time: i64) -> nt::TimeFields {
    let mut fields = nt::TimeFields::default();
    // SAFETY: ntdll's export, over the local time and structure.
    unsafe { nt::RtlTimeToTimeFields(&raw const time, &raw mut fields) };
    fields
}

/// RtlTimeFieldsToTime: the time civil fields name; none for a field out of its range.
pub fn fields_to_time(fields: &nt::TimeFields) -> Option<i64> {
    let mut time = 0i64;
    // SAFETY: ntdll's export, over the structure and the local time.
    (unsafe { nt::RtlTimeFieldsToTime(fields, &raw mut time) } != 0).then_some(time)
}

/// RtlVerifyVersionInfo: whether the system's version meets `mask`'s conditions for `types`
/// against `info`; the status of a refusal.
pub fn verify_version_info(
    info: &nt::OsVersionInfoExW,
    types: u32,
    mask: u64,
) -> Result<(), NtStatus> {
    // SAFETY: ntdll's export, over kernel32's own structure.
    checked(unsafe { nt::RtlVerifyVersionInfo(info, types, mask) })
}

/// NtQuerySystemInformation: the class's structure.
pub fn query_system_information<T: Pod>(class: u32) -> Result<T, NtStatus> {
    let mut value = T::zeroed();
    let out = value.as_bytes_mut();
    // SAFETY: ntdll's export, into the local value's bytes, of their length.
    checked(unsafe {
        nt::NtQuerySystemInformation(
            class,
            out.as_mut_ptr(),
            out.len() as u32,
            core::ptr::null_mut(),
        )
    })?;
    Ok(value)
}

/// NtQuerySystemInformation of a class of no fixed size (the process listing) into kernel32's own
/// bytes: the length the class's answer took, or the failed status with the length the service
/// reported (STATUS_INFO_LENGTH_MISMATCH's: the length it needs).
pub fn query_system_information_into(
    class: u32,
    buffer: &mut [u8],
) -> Result<usize, (NtStatus, usize)> {
    let mut returned = 0u32;
    // SAFETY: ntdll's export, into kernel32's buffer, of its length, and the local length.
    let status = unsafe {
        nt::NtQuerySystemInformation(
            class,
            buffer.as_mut_ptr(),
            buffer.len() as u32,
            &raw mut returned,
        )
    };
    checked(status)
        .map(|()| returned as usize)
        .map_err(|status| (status, returned as usize))
}

/// NtQueryPerformanceCounter: the counter into its place and, when asked, its frequency into
/// another (a caller's place: the service probes it).
pub fn query_performance_counter(
    counter: &mut Out<'_, u64>,
    frequency: Option<&mut Out<'_, u64>>,
) -> Result<(), NtStatus> {
    // SAFETY: ntdll's export, into the places (kernel32's own, or its caller's, which the service
    // probes).
    checked(unsafe { nt::NtQueryPerformanceCounter(counter.as_ptr(), out_pointer(frequency)) })
}

/// NtSetSystemTime: the system time (UTC) set.
pub fn set_system_time(time: u64) -> Result<(), NtStatus> {
    // SAFETY: ntdll's export, over the local time, no previous time asked.
    checked(unsafe { nt::NtSetSystemTime(&raw const time, core::ptr::null_mut()) })
}
