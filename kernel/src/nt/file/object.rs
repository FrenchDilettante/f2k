//! A handle's file object and a request's completion: the access checked, the IO_STATUS_BLOCK and
//! the events signaled, the new handle delivered.

use rtl::nt::IoStatusBlock;

use super::super::call::{UserAddr, UserPtr};
use crate::fs::file::FileObject;
use crate::ob::{ObjectType, Referenced};
use crate::status::*;

/// A file object as a handle names it: the object, referenced, and the access the handle was
/// granted. The handle's access is what the services check, as Windows 2000's do (their
/// ObReferenceObjectByHandle hands them the handle's GrantedAccess): a duplicate made with
/// less access than its source's open reaches the same object with less. `granted` shadows
/// the object's own (the open's), which the value otherwise reads as.
pub struct FileHandle {
    object: Referenced<FileObject>,
    /// The handle's access, the file rights the generic ones map to.
    pub granted: u32,
}

impl core::ops::Deref for FileHandle {
    type Target = Referenced<FileObject>;

    fn deref(&self) -> &Referenced<FileObject> {
        &self.object
    }
}

/// The file object `handle` names in the calling process, referenced, with the handle's access:
/// STATUS_INVALID_HANDLE for a handle naming nothing (a console handle included),
/// STATUS_OBJECT_TYPE_MISMATCH for another kind of object.
pub fn file_object(handle: u32) -> Result<FileHandle, NtStatus> {
    let mut granted = 0;
    let reference = super::super::sync::object_granting(handle, ObjectType::File, |access| {
        granted = ObjectType::File.granted(access);
        true
    })?;
    Ok(FileHandle {
        object: crate::ob::file_object(reference),
        granted,
    })
}

/// Whether a handle was granted any of `rights`; STATUS_ACCESS_DENIED otherwise. None asks
/// for nothing.
pub fn check_access(object: &FileHandle, rights: u32) -> Result<(), NtStatus> {
    if rights != 0 && object.granted & rights == 0 {
        return Err(STATUS_ACCESS_DENIED);
    }
    Ok(())
}

/// Write an IO_STATUS_BLOCK: the status and the information (a fault there is the caller's,
/// past the call's own work: not reported).
pub fn complete(io_status: UserAddr, status: NtStatus, information: u32) {
    let _ = io_status.cast::<IoStatusBlock<u32>>().write(IoStatusBlock {
        status: status.0,
        information,
    });
}

/// The new handle into the caller's slot; a slot that faults takes the handle back
/// (STATUS_ACCESS_VIOLATION).
pub fn deliver(slot: UserPtr<u32>, handle: u32) -> Result<(), NtStatus> {
    if slot.write(handle).is_err() {
        crate::user::args::calling_process().close_handle(handle);
        return Err(STATUS_ACCESS_VIOLATION);
    }
    Ok(())
}

/// The event a read, write or listing signals once it completes, reset now; none for a null
/// handle. STATUS_INVALID_HANDLE or STATUS_OBJECT_TYPE_MISMATCH for a handle naming no event,
/// STATUS_ACCESS_DENIED for one not granted EVENT_MODIFY_STATE (Windows 2000's I/O manager
/// references the event for it). The file object's own event is cleared after it, as the
/// request starts (see [`signal`]).
pub fn completion_event(
    object: &FileObject,
    handle: u32,
) -> Result<Option<crate::ob::ObRef>, NtStatus> {
    let event = if handle == 0 {
        None
    } else {
        let event = super::super::sync::object_needing(
            handle,
            ObjectType::Event,
            crate::ob::access::EVENT_MODIFY_STATE,
        )?;
        let body = event.event();
        crate::level::raised::<crate::level::Dispatch, _>(|dispatch| {
            crate::sched::DISPATCHER.get(dispatch).reset_event(body)
        });
        Some(event)
    };
    let own = object.completion();
    crate::level::raised::<crate::level::Dispatch, _>(|dispatch| {
        crate::sched::DISPATCHER.get(dispatch).reset_event(own)
    });
    Ok(event)
}

/// A request a driver's device would answer through an IRP F2K does not send yet: the stub
/// path (logged; STATUS_NOT_IMPLEMENTED).
pub fn device_request(service: &str) -> NtStatus {
    crate::dbgprint::unhandled(
        "ntdll",
        service,
        format_args!("FileHandle=<a driver's device>"),
        format_args!("the request's IRP to a loaded driver is not yet implemented"),
    );
    STATUS_NOT_IMPLEMENTED
}

/// Signal a completion's event, and the file object's own when the caller named none or the
/// object is synchronous (IopCompleteRequest's: an overlapped request with an event leaves the
/// file's clear), so a wait on the file's handle sees the request done.
pub fn signal(object: &FileObject, event: Option<crate::ob::ObRef>) {
    let own = super::io_checks::sets_own_event(event.is_some(), object.synchronous)
        .then(|| object.completion());
    let body = event.as_ref().map(|event| event.event());
    crate::level::raised::<crate::level::Dispatch, _>(|dispatch| {
        let mut dispatcher = crate::sched::DISPATCHER.get(dispatch);
        if let Some(body) = body {
            dispatcher.set_event(body, 0);
        }
        if let Some(own) = own {
            dispatcher.set_event(own, 0);
        }
    });
}
