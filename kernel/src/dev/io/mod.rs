//! The I/O manager for the drivers NtLoadDriver loads: their DRIVER_OBJECTs, the DEVICE_OBJECTs
//! they make, the names both go by, the file objects a program's opens of a device make, and the
//! IRPs that carry each request to a driver, in Windows 2000's layouts ([`super::ntddk`]).
//!
//! # The names
//!
//! The names are the object namespace's ([`crate::ob::io_names`]), made as Windows 2000's I/O
//! manager makes them: each loaded driver a Driver object named after its service key
//! (`\Driver\F2Kdrvload`), each named device a Device object holding its DEVICE_OBJECT
//! (IoCreateDevice; IoDeleteDevice takes the name away), each link a SymbolicLink object
//! (IoCreateSymbolicLink, `\DosDevices\X` landing in `\??` through Windows 2000's link), all
//! permanent and compared without regard to case. A name in a missing directory is
//! STATUS_OBJECT_PATH_NOT_FOUND, a taken one STATUS_OBJECT_NAME_COLLISION, as `drvload`'s `names`
//! capture shows. A program's open (`\\.\F2Kdrvload`, `\??\F2Kdrvload` from ntdll) walks the
//! namespace as every file open does, through the links, to the driver's device
//! ([`reference_device`]): the rest of the name is the file object's FileName.
//!
//! # The objects
//!
//! Every structure is a block of the I/O manager's arena (a
//! [`KernelHeap`](crate::mem::heap::KernelHeap) over a static pool, kernel memory every address
//! space maps), and a driver's pointers are the blocks' addresses: a driver's DRIVER_OBJECT,
//! DRIVER_EXTENSION, module record (DriverSection) and strings in one block; each DEVICE_OBJECT
//! with its extension, DEVOBJ_EXTENSION and, for a volume's type, VPB in another; a FILE_OBJECT
//! per open; an IRP per request. Each open references its device
//! (ReferenceCount, counted before IRP_MJ_CREATE as IopParseDevice counts it); a device deleted
//! while open waits for its last close (DOE_DELETE_PENDING).
//!
//! # The requests
//!
//! Every request is synchronous, in the caller's thread, at the passive level: the IRP is built
//! with one stack location per StackSize, sent down (IoCallDriver) and completed by the driver
//! (IofCompleteRequest walks the locations back up running their completion routines:
//! [`complete_request`]). Its fields are Windows 2000's for each major function: the create's
//! (IRP_CREATE_OPERATION, security context, options and disposition, requestor mode), the device
//! control's (METHOD_BUFFERED's system buffer, IRP_BUFFERED_IO, IRP_DEALLOCATE_BUFFER,
//! IRP_INPUT_OPERATION), the cleanup's and close's (the kernel's own, IRP_CLOSE_OPERATION), the
//! read's and write's (IRP_READ_OPERATION, IRP_WRITE_OPERATION, a DO_BUFFERED_IO device's system
//! buffer, else the caller's buffer as UserBuffer), the flush's.
//!
//! A driver may leave a request pending (IoMarkIrpPending, STATUS_PENDING) and complete it later,
//! from another request's dispatch (the inverted call) or its cleanup; a completion routine may
//! keep an IRP (STATUS_MORE_PROCESSING_REQUIRED) and complete it again. The IRP is completed only
//! once its walk passes the top ([`Progress`]); until then it and what it points to stay alive.
//! Its sender waits for it off the drivers' stacks, as Windows 2000 waits for a synchronous
//! request: in kernel mode for a create, cleanup or close (as IopParseDevice and IopCloseFile
//! wait), in user mode, interruptible by a termination, for a read, write, device control or
//! flush. A sender terminated while it waits leaves the IRP to its driver; the completion retires
//! it with its system buffer, and the open's close waits for it (the IRP holds its file object).
//! A request's status is then the IRP's, as a synchronous request's final status is.
//!
//! # The stacks and the locks
//!
//! Drivers' code runs on stacks of its own ([`on_driver_stack`]): a kernel stack has too little
//! room left once a system service's frames are on it. Each of the [`DRIVER_STACKS`] is one
//! thread's from its entry to its return ([`Stacks`]); a driver's call back into the I/O manager
//! runs on the stack it is on, and a thread finding every stack taken waits. No lock is held
//! across a driver's call: the tables (names, drivers, opens, references, device lists) change in
//! short steps at the high level, so a dispatch routine that opens a device or waits for another
//! thread's request stops no one. The load lock alone serializes loads and unloads, as Windows
//! 2000's worker runs them one at a time.
//!
//! # The loads
//!
//! NtLoadDriver ([`load_driver`]): the service key opened, `\Driver\<key>` checked free
//! (STATUS_IMAGE_ALREADY_LOADED), the ImagePath read and mapped ([`super::loader`]), the
//! DRIVER_OBJECT made (every MajorFunction entry STATUS_INVALID_DEVICE_REQUEST's refusal), and
//! DriverEntry called with the RegistryPath as Windows 2000's object manager names the key.
//! NtUnloadDriver ([`unload_driver`]): DriverUnload called, the driver's name and image gone.
//! Windows 2000 runs both in a system worker thread of the System process; F2K runs them in the
//! caller's thread standing in for it (the System process current, the previous mode kernel).
//!
//! An unload while a device of the driver is open is deferred, as Windows 2000 defers it: every
//! device marked DOE_UNLOAD_PENDING and the unload succeeds ([`check_unload`]); new opens are
//! STATUS_NO_SUCH_DEVICE ([`open_refusal`]) while earlier ones go on being served; the last
//! reference dropped runs DriverUnload ([`unload_due`]) in the closing thread as the worker, and
//! the driver's name goes, as the `drvload` capture's `unloadopen` block shows. A device deleted
//! while open stays on its driver's list until its last close ([`delete_device`]), holding the
//! unload and keeping its driver object and image. A deferred unload runs under the load lock,
//! once, and only for a driver still loaded.
//!
//! # What a driver sees of threads and processes
//!
//! F2K's threads and processes are not KTHREADs and EPROCESSes: a driver gets a zeroed stand-in of
//! the structure's size per thread and per process, and one for the System process
//! (KeGetCurrentThread, IoGetCurrentProcess, PsInitialSystemProcess). They compare as the real
//! ones do; their fields read zero.
//!
//! Recorded seams: every request is waited for, an overlapped file object's too (Windows 2000
//! returns STATUS_PENDING and completes through an APC); no IRP is cancelled (IoCancelIrp,
//! IoCancelThreadIo); a request a driver sends from inside another driver call and leaves pending
//! is waited for on the stack it is on; only METHOD_BUFFERED device controls are served, and no
//! DO_DIRECT_IO read or write (no MDL); a driver whose DriverEntry fails or whose unload leaves
//! devices behind keeps its image mapped.

// --- The requests' shape (host-visible: the fakes and the mount's packet build on it) --------

use crate::dev::ntddk::IoStackLocation;

/// A request for a device: the IRP's fields its builder sets, the minor function included (a
/// mount's IRP_MN_MOUNT_VOLUME; the plain device requests carry 0, IRP_MN_USER_FS_REQUEST's
/// zero is the documented "user request" for the other majors too).
pub struct Request {
    pub major: u8,
    pub minor: u8,
    pub flags: u32,
    pub requestor_mode: u8,
    pub user_buffer: u32,
    pub file_object: u32,
    pub parameters: [u32; 4],
}

/// The stack location a request's send fills: the major and minor function, the parameters, and
/// the file object, all from `request` (the location the driver is sent).
pub fn fill_location(location: &mut IoStackLocation, request: &Request) {
    location.major_function = request.major;
    location.minor_function = request.minor;
    location.parameters = request.parameters;
    location.file_object = request.file_object;
}

mod completion;
mod file_object;
mod names;
mod registry;
mod stacks;
mod unload;
mod vsnprintf;

pub use file_object::*;
// Reached only from the target's code; host builds reference no name through it.
#[cfg_attr(not(target_arch = "x86"), allow(unused_imports))]
pub use names::*;
pub use stacks::*;
// Reached only from the drivers' side on the host (the target's I/O manager and ntoskrnl's
// exports).
#[cfg_attr(not(target_arch = "x86"), allow(unused_imports))]
pub use {completion::*, registry::*, unload::*, vsnprintf::*};

#[cfg(target_arch = "x86")]
mod device;
#[cfg(target_arch = "x86")]
mod dispatch;
#[cfg(target_arch = "x86")]
mod driver_stack;
#[cfg(target_arch = "x86")]
mod load;
#[cfg(target_arch = "x86")]
mod manager;
#[cfg(target_arch = "x86")]
mod opens;
#[cfg(target_arch = "x86")]
mod stand_in;
#[cfg(target_arch = "x86")]
mod transfers;

#[cfg(target_arch = "x86")]
pub use {
    device::*,
    dispatch::*,
    driver_stack::*,
    load::*,
    manager::*,
    opens::*,
    stand_in::*,
    transfers::*,
};

#[cfg(test)]
mod tests {
    use super::*;

    /// The location a request's send fills carries the request's minor function: a mount's
    /// IRP_MN_MOUNT_VOLUME reaches the stack location the driver is sent, not the zero default.
    #[test]
    fn the_location_a_request_fills_carries_its_minor() {
        let request = Request {
            major: 0x0D,
            minor: 0x01,
            flags: 0,
            requestor_mode: 0,
            user_buffer: 0,
            file_object: 0xF1,
            parameters: [1, 2, 3, 4],
        };
        let mut location = IoStackLocation::default();
        fill_location(&mut location, &request);
        assert_eq!(location.major_function, 0x0D);
        assert_eq!(location.minor_function, 0x01);
        assert_eq!(location.parameters, [1, 2, 3, 4]);
        assert_eq!(location.file_object, 0xF1);
    }
}
