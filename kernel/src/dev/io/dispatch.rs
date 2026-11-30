//! The dispatch: an IRP built, sent down to its driver, waited for and given back.

use core::mem::size_of;

use super::*;
use crate::dev::ntddk::*;
use crate::level;
use crate::mem::pool::Block;
use crate::sched::event::{Event, EventKind};
use crate::sched::wait::{WaitMode, WaitReason, WaitableId};
use crate::status::*;

// A driver's routines: its own code, run unchecked as Windows runs it, so each call vouches.
type DispatchRoutine = unsafe extern "stdcall" fn(u32, u32) -> i32;
type CompletionRoutine = unsafe extern "stdcall" fn(u32, u32, u32) -> i32;
pub(super) type DriverEntryRoutine = unsafe extern "stdcall" fn(u32, u32) -> i32;
pub(super) type UnloadRoutine = unsafe extern "stdcall" fn(u32);

/// A routine of a driver's, by its address.
///
/// # Safety
///
/// `address` is a routine of the driver's image (or the kernel's) of type `F`.
pub(super) unsafe fn routine<F: Copy>(address: u32) -> F {
    assert_eq!(size_of::<F>(), size_of::<usize>());
    // SAFETY: the caller's contract: a function of this signature lies at `address`.
    unsafe { core::mem::transmute_copy(&(address as usize)) }
}

/// The I/O manager's answer for a major function the driver did not set
/// (IopInvalidDeviceRequest): STATUS_INVALID_DEVICE_REQUEST, completed.
pub(super) extern "stdcall" fn invalid_device_request(_device: u32, irp: u32) -> i32 {
    // SAFETY: the routine's contract, unchecked as Windows': a dispatch routine is handed the
    // IRP the I/O manager sent its device, live and not completed yet (see `at`).
    let packet = unsafe { at::<Irp>(irp) };
    packet.io_status_status = STATUS_INVALID_DEVICE_REQUEST.0 as i32;
    packet.io_status_information = 0;
    // SAFETY: as above: the IRP sent, completed once, here.
    unsafe { complete_irp(irp, IO_NO_INCREMENT) };
    STATUS_INVALID_DEVICE_REQUEST.0 as i32
}

/// The I/O manager's record of a request, in the IRP's block before the IRP: its progress, the
/// event its sender waits on, the open it counts on (whose close waits for it), and the system
/// buffer the IRP owns until its sender takes it back, or its retirement gives it back.
struct Tail {
    progress: Progress,
    event: Event,
    file: Option<DeviceFile>,
    system: Option<Block>,
}

/// The record's room before the IRP.
const TAIL: u32 = size_of::<Tail>().next_multiple_of(8) as u32;

/// The record of the request whose IRP is at `irp`.
fn tail(irp: u32) -> *mut Tail {
    (irp - TAIL) as usize as *mut Tail
}

/// The event the sender of the IRP at `irp` waits on.
///
/// # Safety
///
/// `irp` is an IRP [`send`] made and not given back yet.
unsafe fn completion_event(irp: u32) -> WaitableId {
    // SAFETY: the caller's contract: the record's event, named at its block's making and alive
    // with the IRP.
    unsafe { (*tail(irp)).event.id() }
}

/// The requests' lives over the kernel's memory and the drivers' routines: made only by
/// [`Kernel::new`], whose contract its methods rely on.
struct Kernel(());

impl Kernel {
    /// The kernel's side of the requests.
    ///
    /// # Safety
    ///
    /// Every IRP address its methods are handed (through [`call`], [`complete_request`] and the
    /// rest of the requests' lives) is an IRP [`send`] made and not given back yet: the I/O
    /// manager's own, or one a driver hands back as the one it was sent (unchecked, as on
    /// Windows).
    unsafe fn new() -> Self {
        Self(())
    }
}

impl Packets for Kernel {
    fn irp(&mut self, irp: u32) -> &mut Irp {
        // SAFETY: an IRP of the I/O manager's, alive while its request is (`Kernel::new`'s
        // contract; see `at`).
        unsafe { at::<Irp>(irp) }
    }

    fn location(&mut self, irp: u32, number: i8) -> &mut IoStackLocation {
        // Wrapping: a driver's own CurrentLocation names the location, valid or not.
        let index = (i32::from(number) - 1) as u32;
        let address = (irp + size_of::<Irp>() as u32)
            .wrapping_add(index.wrapping_mul(size_of::<IoStackLocation>() as u32));
        // SAFETY: a location of the IRP's (`Kernel::new`'s contract), inside its block (see
        // `at`).
        unsafe { at::<IoStackLocation>(address) }
    }

    fn transition(&mut self, irp: u32, change: fn(Progress) -> Progress) -> Progress {
        with_io(|_| {
            // SAFETY: the IRP's record (`Kernel::new`'s contract; see `tail`); the I/O manager's
            // cell lock, held for the closure, holds every other transition off on any processor.
            let progress = unsafe { &mut (*tail(irp)).progress };
            let before = *progress;
            *progress = change(before);
            before
        })
    }

    fn dispatch(&mut self, entry: u32, device: u32, irp: u32) -> NtStatus {
        // SAFETY: the driver's MajorFunction entry: the driver's routine, or the I/O manager's.
        let dispatch = unsafe { routine::<DispatchRoutine>(entry) };
        // SAFETY: the driver's routine, taken unchecked as Windows takes it, handed its device
        // and the IRP sent to it.
        NtStatus(unsafe { dispatch(device, irp) } as u32)
    }

    fn completion(&mut self, address: u32, device: u32, irp: u32, context: u32) -> NtStatus {
        // SAFETY: a completion routine the driver set on its location.
        let completion = unsafe { routine::<CompletionRoutine>(address) };
        // SAFETY: the driver's routine, taken unchecked as Windows takes it, handed the context
        // the driver set beside it.
        NtStatus(unsafe { completion(device, irp, context) } as u32)
    }

    fn wake(&mut self, irp: u32, boost: i8) {
        // SAFETY: an IRP `send` made, not given back (`Kernel::new`'s contract).
        let event = unsafe { completion_event(irp) };
        level::raised::<crate::level::Dispatch, _>(|dispatch| {
            crate::sched::DISPATCHER
                .get(dispatch)
                .set_event(event, boost)
        });
    }

    fn retire(&mut self, irp: u32) {
        // SAFETY: an IRP `send` made (`Kernel::new`'s contract), retired once: its completion
        // passed the top with its sender gone, so nothing reaches it any more.
        drop(unsafe { give_back(irp) });
    }
}

/// IofCompleteRequest(Irp, PriorityBoost) (see [`complete_request`]).
///
/// # Safety
///
/// `irp` is an IRP the I/O manager sent ([`send`]) and not given back yet: a driver's own, as
/// Windows takes it, unchecked.
pub unsafe fn complete_irp(irp: u32, boost: i8) {
    // SAFETY: the caller's contract: an IRP `send` made, not given back.
    let mut kernel = unsafe { Kernel::new() };
    complete_request(&mut kernel, irp, boost);
}

/// A request for a device: the IRP's fields its builder sets.
pub struct Request {
    pub major: u8,
    pub flags: u32,
    pub requestor_mode: u8,
    pub user_buffer: u32,
    pub file_object: u32,
    pub parameters: [u32; 4],
}

/// A request sent: its IRP, and what its dispatch routine left.
pub(super) struct Sent {
    irp: u32,
    dispatched: Dispatched,
}

/// The IRP for `request` built and sent down to `device` (IoCallDriver), on the drivers'
/// stack. `file` is the open it counts on (its close waits for the IRP), `system` the
/// SystemBuffer, the IRP's until its sender takes it back ([`finish`]).
///
/// # Safety
///
/// `device` is a DEVICE_OBJECT of a loaded driver's, which the caller keeps alive for the
/// request (an open's reference on it, or the open's create).
pub(super) unsafe fn send(
    device: u32,
    request: &Request,
    file: Option<DeviceFile>,
    system: Option<Block>,
) -> Result<Sent, NtStatus> {
    // SAFETY: the caller's contract: a device of a loaded driver (see `at`).
    let object = unsafe { at::<DeviceObject>(device) };
    // StackSize is a CCHAR: a driver's larger one cannot be counted in the IRP.
    let stack_count = object.stack_size.clamp(1, i8::MAX as u8 - 1);
    let driver = object.driver_object;
    let size = irp_size(stack_count);
    let block = allocate(TAIL as usize + size).ok_or(STATUS_INSUFFICIENT_RESOURCES)?;
    let irp = block + TAIL;
    let system_buffer = system.as_ref().map_or(0, Block::virtual_address);
    // SAFETY: the record's room in the block just made...
    unsafe {
        tail(irp).write(Tail {
            progress: Progress::Sent,
            event: Event::new(EventKind::Notification, false),
            file,
            system,
        })
    };
    // SAFETY: ... where its event, just written, is named at its place.
    unsafe { (*tail(irp)).event.init() };
    if let Some(file) = file {
        with_io(|io| {
            if let Some(slot) = io.files.get_mut(file) {
                slot.in_flight += 1;
            }
        });
    }
    let first_location = irp + size_of::<Irp>() as u32;
    // SAFETY: the IRP just made, given back only once its request is over ([`finish`]).
    let mut kernel = unsafe { Kernel::new() };
    {
        // SAFETY: the IRP's block, just made (see `at`).
        let packet = unsafe { at::<Irp>(irp) };
        packet.kind = IO_TYPE_IRP;
        packet.size = size as u16;
        packet.flags = request.flags;
        packet.system_buffer = system_buffer;
        packet.requestor_mode = request.requestor_mode;
        packet.stack_count = stack_count as i8;
        packet.current_location = stack_count as i8 + 1;
        packet.current_stack_location =
            first_location + u32::from(stack_count) * size_of::<IoStackLocation>() as u32;
        packet.user_buffer = request.user_buffer;
        packet.thread = current_thread();
        packet.original_file_object = request.file_object;
        // The location the driver is sent: the last.
        let location = kernel.location(irp, stack_count as i8);
        location.major_function = request.major;
        location.parameters = request.parameters;
        location.file_object = request.file_object;
    }
    // SAFETY: the driver's object (see `at`).
    let entry = unsafe { at::<DriverObject>(driver) }.major_function[usize::from(request.major)];
    let entry = if entry == 0 {
        invalid_device_request as *const () as u32
    } else {
        entry
    };
    let dispatched = call(&mut kernel, irp, device, entry);
    Ok(Sent { irp, dispatched })
}

/// A sent request's end, off the drivers' stack: a pending request waited for in `mode`, its
/// outcome taken, its IRP given back and its system buffer returned to the sender. A user-mode
/// wait a termination interrupts leaves the IRP to its completion to retire, and the request
/// ends with the wait's status (STATUS_USER_APC).
pub(super) fn finish(sent: Sent, mode: WaitMode) -> Result<(Outcome, Option<Block>), NtStatus> {
    let irp = sent.irp;
    // SAFETY: the IRP `send` made (a `Sent` is made there alone, and taken here once), given
    // back below or by its completion, after the last use of this `Kernel`.
    let mut kernel = unsafe { Kernel::new() };
    if !sent.dispatched.completed && !await_completion(&mut kernel, irp) {
        // SAFETY: as above: the IRP, not given back yet.
        let event = unsafe { completion_event(irp) };
        let status = crate::sched::wait::wait_current_with(|dispatcher, thread, stamp, _| {
            dispatcher.wait_for(
                thread,
                event,
                WaitReason::Executive,
                mode,
                false,
                None,
                stamp,
            )
        });
        if status != STATUS_SUCCESS && abandon(&mut kernel, irp) {
            return Err(status);
        }
    }
    let outcome = outcome(&mut kernel, irp, sent.dispatched);
    // SAFETY: as above: the request completed and its outcome taken, nothing reaches the IRP.
    Ok((outcome, unsafe { give_back(irp) }))
}

/// A request's IRP given back with its record: its system buffer, and its count on its open,
/// whose close, put off for the request, runs once the open's last request goes.
///
/// # Safety
///
/// `irp` is an IRP [`send`] made whose request is over (completed past its top, its outcome
/// taken or its sender gone), given back once: nothing reaches it any more.
pub(super) unsafe fn give_back(irp: u32) -> Option<Block> {
    // SAFETY: the caller's contract: the IRP's record (see `tail`), read out once.
    let (file, system) = unsafe {
        let record = &mut *tail(irp);
        (record.file.take(), record.system.take())
    };
    // SAFETY: the IRP's block, its record read out: its request is over and nothing names it.
    unsafe { release(irp - TAIL) };
    if let Some(file) = file {
        let close = with_io(|io| {
            let slot = io.files.get_mut(file)?;
            slot.in_flight -= 1;
            Some(slot.in_flight == 0 && slot.closing)
        });
        if close == Some(true) {
            close_now(file);
        }
    }
    system
}
