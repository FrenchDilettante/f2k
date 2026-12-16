//! The opens of a device: IRP_MJ_CREATE, the open's record, IRP_MJ_CLEANUP and IRP_MJ_CLOSE.

use core::mem::size_of;

use super::*;
use crate::dev::ntddk::*;
use crate::sched::wait::WaitMode;
use crate::slots::{Chunk, KERNEL_PAGES};
use crate::status::*;

/// What an open asks of the device (IRP_MJ_CREATE's parameters).
pub struct OpenRequest {
    /// The access asked for, the generic rights mapped (the security context's DesiredAccess).
    pub desired_access: u32,
    pub disposition: u32,
    pub options: u32,
    pub file_attributes: u16,
    pub share_access: u16,
    pub synchronous: bool,
}

/// The create: a FILE_OBJECT for the device `referenced` holds ([`reference_device`]),
/// IRP_MJ_CREATE sent down, the open recorded: its context and the I/O status's Information. A
/// refusal drops the reference and the object. A pending create is waited for in kernel mode,
/// as IopParseDevice waits, its file object and security context alive until it completes.
pub fn create(
    referenced: Referenced,
    request: &OpenRequest,
) -> Result<(DeviceFile, u32), NtStatus> {
    let resolved = core::mem::ManuallyDrop::new(referenced).0;
    let device = resolved.device;
    let Some((file, context)) = open_file_object(&resolved, request) else {
        // SAFETY: the device `referenced` held, its reference given back here once.
        unsafe { dereference_device(device) };
        return Err(STATUS_INSUFFICIENT_RESOURCES);
    };
    let create = Request {
        major: crate::dev::irp::IRP_MJ_CREATE,
        minor: 0,
        flags: IRP_CREATE_OPERATION | IRP_SYNCHRONOUS_API | IRP_DEFER_IO_COMPLETION,
        requestor_mode: USER_MODE,
        user_buffer: 0,
        file_object: file,
        parameters: [
            context,
            request.disposition << 24 | request.options & 0x00FF_FFFF,
            u32::from(request.file_attributes) | u32::from(request.share_access) << 16,
            0,
        ],
    };
    // SAFETY: the referenced device, kept by the reference until the open is recorded or
    // refused.
    let outcome = on_driver_stack(|| unsafe { send(device, &create, None, None) })
        .and_then(|sent| finish(sent, WaitMode::Kernel));
    // SAFETY: the create's security context, which the request, now over, alone named.
    unsafe { release(context) };
    let status = match outcome {
        Ok((outcome, _)) if !nt_error(outcome.status) => {
            // SAFETY: the file object just made, of the referenced device, whose reference the
            // record takes over.
            match unsafe { record_open(file, device) } {
                Ok(handle) => return Ok((handle, outcome.information)),
                Err(status) => {
                    // SAFETY: as above: the open's device and file object, still alive.
                    unsafe { send_close(device, file, crate::dev::irp::IRP_MJ_CLEANUP) };
                    // SAFETY: as above.
                    unsafe { send_close(device, file, crate::dev::irp::IRP_MJ_CLOSE) };
                    status
                }
            }
        }
        Ok((outcome, _)) => outcome.status,
        Err(status) => status,
    };
    // SAFETY: the file object just made, named by no record, and the device's reference
    // `referenced` held, both given back here once.
    Err(unsafe { refuse_open(file, device, status) })
}

/// Record an open of `device` through the FILE_OBJECT `file`: its id. A needed chunk is made
/// outside the I/O manager's state (where taking pages is legal) and adopted inside, or given
/// back if another open adopted one first. STATUS_TOO_MANY_OPENED_FILES past the u16 index,
/// STATUS_INSUFFICIENT_RESOURCES when the pool is full.
///
/// # Safety
///
/// `file` is a FILE_OBJECT of `device`'s and `device` a device the caller holds a reference on:
/// the record, read by every later request on the open, takes both over.
unsafe fn record_open(file: u32, device: u32) -> Result<DeviceFile, NtStatus> {
    loop {
        let recorded = with_io(|io| {
            if io.files.needs_chunk(0) {
                return Err(Some(io.files.next_chunk()));
            }
            let (id, slot) = io.files.allocate(0).map_err(|_| None)?;
            *slot = FileSlot {
                file_object: file,
                device,
                in_flight: 0,
                closing: false,
            };
            Ok(id)
        });
        let number = match recorded {
            Ok(id) => return Ok(id),
            Err(None) => return Err(STATUS_TOO_MANY_OPENED_FILES),
            Err(Some(number)) => number,
        };
        let chunk = Chunk::make(number, &KERNEL_PAGES).ok_or(STATUS_INSUFFICIENT_RESOURCES)?;
        if let Err(refused) = with_io(|io| io.files.adopt(chunk)) {
            refused.chunk.give_back(&KERNEL_PAGES);
        }
    }
}

/// An open refused with `status`: its file object and its reference on the device gone.
///
/// # Safety
///
/// As [`free_file_object`]'s for `file`, and [`dereference_device`]'s for `device`.
unsafe fn refuse_open(file: u32, device: u32, status: NtStatus) -> NtStatus {
    // SAFETY: the caller's contract.
    unsafe { free_file_object(file) };
    // SAFETY: the caller's contract.
    unsafe { dereference_device(device) };
    status
}

/// A FILE_OBJECT for an open of `resolved` (its FileName the rest of the name after the
/// device's), and the IO_SECURITY_CONTEXT its create names: their addresses.
fn open_file_object(resolved: &Resolved, request: &OpenRequest) -> Option<(u32, u32)> {
    let rest = resolved.rest.units();
    let file = allocate(size_of::<FileObject>() + rest.len() * 2)?;
    let Some(context) = allocate(size_of::<IoSecurityContext>()) else {
        // SAFETY: the block just made, named by nothing yet.
        unsafe { release(file) };
        return None;
    };
    // SAFETY: the blocks just made (see `at`).
    let object = unsafe { at::<FileObject>(file) };
    object.kind = IO_TYPE_FILE;
    object.size = size_of::<FileObject>() as u16;
    object.device_object = resolved.device;
    object.flags = if request.synchronous {
        FO_SYNCHRONOUS_IO
    } else {
        0
    };
    if !rest.is_empty() {
        let names = file + size_of::<FileObject>() as u32;
        let file_name = file + core::mem::offset_of!(FileObject, file_name) as u32;
        // SAFETY: the file object's block, just made: its FileName, and the name's units past
        // the object.
        unsafe { place_string(file_name, names, rest, rest.len() * 2) };
    }
    // SAFETY: the security context's block.
    let security = unsafe { at::<IoSecurityContext>(context) };
    security.desired_access = request.desired_access;
    security.full_create_options = request.disposition << 24 | request.options;
    Some((file, context))
}

/// An open's FILE_OBJECT given back.
///
/// # Safety
///
/// `file` is a FILE_OBJECT [`open_file_object`] made, which nothing names any more (its close
/// retires it, or its create refused it).
unsafe fn free_file_object(file: u32) {
    // SAFETY: the caller's contract.
    unsafe { release(file) };
}

/// The open `file` names: its FILE_OBJECT and its device; none for a record gone.
pub(super) fn open_of(file: DeviceFile) -> Option<(u32, u32)> {
    with_io(|io| {
        let slot = io.files.get(file)?;
        Some((slot.file_object, slot.device))
    })
}

/// IRP_MJ_CLEANUP or IRP_MJ_CLOSE for `file`, the kernel's own request (whatever the driver
/// answers: a cleanup or a close cannot fail), waited for in kernel mode when the driver
/// leaves it pending, as Windows 2000's IopCloseFile and IopDeleteFile wait.
///
/// # Safety
///
/// `device` is a device the open holds a reference on, and `file` the open's FILE_OBJECT, both
/// alive for the request.
unsafe fn send_close(device: u32, file: u32, major: u8) {
    let close = Request {
        major,
        minor: 0,
        flags: IRP_CLOSE_OPERATION | IRP_SYNCHRONOUS_API,
        requestor_mode: KERNEL_MODE,
        user_buffer: 0,
        file_object: file,
        parameters: [0; 4],
    };
    // SAFETY: the caller's contract: the open's referenced device.
    if let Ok(sent) = on_driver_stack(|| unsafe { send(device, &close, None, None) }) {
        let _ = finish(sent, WaitMode::Kernel);
    }
}

/// An open's cleanup, its last handle closed: IRP_MJ_CLEANUP (where a driver completes, or
/// cancels, the requests it holds pending for the open).
pub fn cleanup(file: DeviceFile) {
    if let Some((object, device)) = open_of(file) {
        // SAFETY: the open's record: its referenced device and its file object, which go only
        // at its close.
        unsafe { send_close(device, object, crate::dev::irp::IRP_MJ_CLEANUP) };
    }
}

/// An open's close, its last reference gone: IRP_MJ_CLOSE, then its FILE_OBJECT and device
/// reference go. While a request of an abandoned sender is still in its driver's hands, the
/// close waits for its completion, as Windows 2000's IRP holds its file object.
pub fn close(file: DeviceFile) {
    let now = with_io(|io| {
        let Some(slot) = io.files.get_mut(file) else {
            return false;
        };
        slot.closing = slot.in_flight > 0;
        !slot.closing
    });
    if now {
        close_now(file);
    }
}

/// The close itself (see [`close`]).
pub(super) fn close_now(file: DeviceFile) {
    let Some((object, device)) = open_of(file) else {
        return;
    };
    // SAFETY: the open's record: its referenced device and its file object, alive until just
    // below.
    unsafe { send_close(device, object, crate::dev::irp::IRP_MJ_CLOSE) };
    with_io(|io| io.files.free(file));
    // SAFETY: the record that named it just freed, and the close runs once (`close` or the last
    // request's `give_back`): the file object goes once.
    unsafe { free_file_object(object) };
    // SAFETY: as above: the record's reference on its device, given back once.
    unsafe { dereference_device(device) };
}
