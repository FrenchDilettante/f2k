//! Named pipes, and the file system and device controls.

use super::files::Transfer;
use super::seam::{pointer, written, Destination, NtStatus, Source};
use crate::edge::Out;
use crate::nt::{self, IoStatus, ObjectAttributes};

/// What NtCreateNamedPipeFile asks beyond an open's arguments: the pipe's type, read mode and
/// completion mode, how many instances it allows, its queues' quotas, and the default timeout a
/// client's wait for it takes.
pub struct NamedPipe {
    pub pipe_type: u32,
    pub read_mode: u32,
    pub completion_mode: u32,
    pub maximum_instances: u32,
    pub inbound_quota: u32,
    pub outbound_quota: u32,
    pub default_timeout: Option<i64>,
}

/// NtCreateNamedPipeFile: a pipe the attributes name made, its server end's handle answered.
pub fn create_named_pipe_file(
    access: u32,
    attributes: &ObjectAttributes,
    share: u32,
    disposition: u32,
    options: u32,
    pipe: &NamedPipe,
) -> Result<u32, NtStatus> {
    let mut io_status = IoStatus::default();
    // SAFETY: ntdll's export, over the attributes (their name a counted string whose buffer holds
    // its length) and the timeout (a live reference, or null for none), into the local handle and
    // I/O status.
    written(|handle| unsafe {
        nt::NtCreateNamedPipeFile(
            handle,
            access,
            attributes,
            &raw mut io_status,
            share,
            disposition,
            options,
            pipe.pipe_type,
            pipe.read_mode,
            pipe.completion_mode,
            pipe.maximum_instances,
            pipe.inbound_quota,
            pipe.outbound_quota,
            pointer(pipe.default_timeout.as_ref()),
        )
    })
}

/// NtFsControlFile, synchronously: the control `code` on the open file, from `input` into
/// `output`. Its I/O status for a success, an informational status or a warning (a peek's
/// STATUS_BUFFER_OVERFLOW: the output as long as it fits, the I/O status counting it); the status
/// of an error.
pub fn fs_control_file(
    file: u32,
    code: u32,
    input: &[u8],
    output: &mut [u8],
) -> Result<IoStatus, NtStatus> {
    let mut io_status = IoStatus::default();
    // SAFETY: ntdll's export: it reads no more than the input and writes no more than the output
    // (their lengths passed with them), and the local I/O status.
    let status = unsafe {
        nt::NtFsControlFile(
            file,
            0,
            0,
            0,
            &raw mut io_status,
            code,
            input.as_ptr(),
            input.len() as u32,
            output.as_mut_ptr(),
            output.len() as u32,
        )
    };
    if status & 0xC000_0000 == 0xC000_0000 {
        return Err(status);
    }
    Ok(io_status)
}

/// DeviceIoControl's service: NtFsControlFile for a file system's code (FILE_DEVICE_FILE_SYSTEM
/// in its device type), NtDeviceIoControlFile for any other, as `transfer` says (its event and
/// APC context; no offset), the I/O status in `io_status`; the service's status as it answers it.
pub fn device_control(
    file: u32,
    code: u32,
    transfer: Transfer<'_>,
    io_status: &mut Out<'_, IoStatus>,
    input: Source<'_>,
    output: Destination<'_>,
) -> NtStatus {
    use rtl::device::FILE_DEVICE_FILE_SYSTEM;
    let (event, context, _) = transfer.arguments();
    let service = if code >> 16 == FILE_DEVICE_FILE_SYSTEM {
        nt::NtFsControlFile
    } else {
        nt::NtDeviceIoControlFile
    };
    // SAFETY: ntdll's export: the service probes the input and the output (their lengths passed
    // with them) and the I/O status place, as the kernel reads and writes a caller's memory.
    unsafe {
        service(
            file,
            event,
            0,
            context,
            io_status.as_ptr(),
            code,
            input.address as *const u8,
            input.length as u32,
            output.address as *mut u8,
            output.length as u32,
        )
    }
}
