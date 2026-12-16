//! The requests on an open: device controls, reads and writes, and flushes.

use super::*;
use crate::dev::ntddk::*;
use crate::mem::pool::Block;
use crate::sched::wait::WaitMode;
use crate::status::*;

/// IRP_MJ_DEVICE_CONTROL for `file`, METHOD_BUFFERED: the system buffer (`system`, holding the
/// input; none with no buffers), which the IRP owns until it is handed back with the outcome,
/// and the lengths, the caller's output buffer the IRP's UserBuffer. A request the driver
/// leaves pending is waited for (see [`finish`]).
pub fn device_control(
    file: DeviceFile,
    code: u32,
    system: Option<Block>,
    input_length: u32,
    output_length: u32,
    user_output: u32,
) -> Result<(Outcome, Option<Block>), NtStatus> {
    let (object, device) = open_of(file).ok_or(STATUS_INVALID_HANDLE)?;
    let flags = if input_length != 0 || output_length != 0 {
        IRP_BUFFERED_IO
            | IRP_DEALLOCATE_BUFFER
            | if user_output != 0 {
                IRP_INPUT_OPERATION
            } else {
                0
            }
    } else {
        0
    };
    let control = Request {
        major: crate::dev::irp::IRP_MJ_DEVICE_CONTROL,
        minor: 0,
        flags,
        requestor_mode: USER_MODE,
        user_buffer: if flags == 0 { 0 } else { user_output },
        file_object: object,
        parameters: [output_length, input_length, code, 0],
    };
    // SAFETY: the open's referenced device, from its record (`open_of`), kept until its close,
    // which waits for this request.
    let sent = on_driver_stack(|| unsafe { send(device, &control, Some(file), system) })?;
    finish(sent, WaitMode::User)
}

/// The DO_* flags of the device an open is of (its buffering: DO_BUFFERED_IO, DO_DIRECT_IO,
/// or neither).
pub fn device_flags(file: DeviceFile) -> u32 {
    open_of(file).map_or(0, |(_, device)| {
        // SAFETY: an open's device (see `at`): the open references it.
        unsafe { at::<DeviceObject>(device) }.flags
    })
}

/// What a read or a write moves: the system buffer (none but for a DO_BUFFERED_IO device's
/// transfer, a block holding a write's bytes, the IRP's until it is handed back), the
/// caller's buffer, the length, and the offset (none for the file object's
/// CurrentByteOffset).
pub struct Transfer {
    pub system: Option<Block>,
    pub user_buffer: u32,
    pub length: u32,
    pub offset: Option<u64>,
}

/// IRP_MJ_READ or IRP_MJ_WRITE (`major`) for `file`: Parameters.Read (the length, the key,
/// the offset), IRP_READ_OPERATION or IRP_WRITE_OPERATION with IRP_DEFER_IO_COMPLETION, and
/// for a system buffer IRP_BUFFERED_IO and IRP_DEALLOCATE_BUFFER (a read's
/// IRP_INPUT_OPERATION too). A synchronous file object's CurrentByteOffset moves past what the
/// driver moved. A request the driver leaves pending is waited for (see [`finish`]).
pub fn read_write(
    file: DeviceFile,
    major: u8,
    transfer: Transfer,
) -> Result<(Outcome, Option<Block>), NtStatus> {
    let (object, device) = open_of(file).ok_or(STATUS_INVALID_HANDLE)?;
    // SAFETY: the open's FILE_OBJECT (see `at`).
    let file_object = unsafe { at::<FileObject>(object) };
    let offset = transfer.offset.unwrap_or(file_object.current_byte_offset);
    let read = major == crate::dev::irp::IRP_MJ_READ;
    let buffered = if transfer.system.is_none() {
        0
    } else {
        IRP_BUFFERED_IO | IRP_DEALLOCATE_BUFFER | if read { IRP_INPUT_OPERATION } else { 0 }
    };
    let operation = if read {
        IRP_READ_OPERATION
    } else {
        IRP_WRITE_OPERATION
    };
    let request = Request {
        major,
        minor: 0,
        flags: operation | IRP_DEFER_IO_COMPLETION | buffered,
        requestor_mode: USER_MODE,
        user_buffer: transfer.user_buffer,
        file_object: object,
        parameters: [transfer.length, 0, offset as u32, (offset >> 32) as u32],
    };
    // SAFETY: the open's referenced device, from its record (`open_of`), kept until its close,
    // which waits for this request.
    let sent = on_driver_stack(|| unsafe { send(device, &request, Some(file), transfer.system) })?;
    let (outcome, system) = finish(sent, WaitMode::User)?;
    if file_object.flags & FO_SYNCHRONOUS_IO != 0 && !nt_error(outcome.status) {
        file_object.current_byte_offset = position_after(offset, outcome.information);
    }
    Ok((outcome, system))
}

/// IRP_MJ_FLUSH_BUFFERS for `file`, waited for when the driver leaves it pending.
pub fn flush(file: DeviceFile) -> Result<Outcome, NtStatus> {
    let (object, device) = open_of(file).ok_or(STATUS_INVALID_HANDLE)?;
    let request = Request {
        major: crate::dev::irp::IRP_MJ_FLUSH_BUFFERS,
        minor: 0,
        flags: IRP_SYNCHRONOUS_API,
        requestor_mode: USER_MODE,
        user_buffer: 0,
        file_object: object,
        parameters: [0; 4],
    };
    // SAFETY: the open's referenced device, from its record (`open_of`), kept until its close,
    // which waits for this request.
    let sent = on_driver_stack(|| unsafe { send(device, &request, Some(file), None) })?;
    finish(sent, WaitMode::User).map(|(outcome, _)| outcome)
}
