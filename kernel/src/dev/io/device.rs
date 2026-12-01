//! Devices and links (IoCreateDevice, IoDeleteDevice, IoCreateSymbolicLink), and the references
//! an open holds on a device.

use core::mem::size_of;

use super::*;
use crate::dev::ntddk::*;
use crate::nt::attributes::Name;
use crate::ob::ObjectType;
use crate::status::*;

/// What IoCreateDevice is asked.
pub struct DeviceRequest<'a> {
    pub driver: u32,
    pub extension: u32,
    pub name: Option<&'a [u16]>,
    pub device_type: u32,
    pub characteristics: u32,
    pub exclusive: bool,
}

/// Whether a device of this type carries a volume (IopCreateVpb's types).
fn has_volume(device_type: u32) -> bool {
    matches!(
        device_type,
        FILE_DEVICE_DISK | FILE_DEVICE_CD_ROM | FILE_DEVICE_TAPE | FILE_DEVICE_VIRTUAL_DISK
    )
}

/// IoCreateDevice: the DEVICE_OBJECT made (its extension after it, zeroed; its
/// DEVOBJ_EXTENSION; a VPB for a volume's type), named (a name's errors before anything is
/// made), and put first on its driver's list, DO_DEVICE_INITIALIZING set.
///
/// # Safety
///
/// `request.driver` is a loaded driver's DRIVER_OBJECT (see [`at`]): the caller's own, unchecked,
/// as Windows takes it.
pub unsafe fn create_device(request: &DeviceRequest) -> Result<u32, NtStatus> {
    let mut path = request.name.map(path_of).transpose()?;
    let extension = (request.extension as usize).next_multiple_of(8);
    let volume = has_volume(request.device_type);
    let device_size = size_of::<DeviceObject>();
    let dope_at = device_size + extension;
    let vpb_at = dope_at + size_of::<DevObjExtension>();
    let total = vpb_at + if volume { size_of::<Vpb>() } else { 0 };
    let block = allocate(total).ok_or(STATUS_INSUFFICIENT_RESOURCES)?;
    // SAFETY: the block just made, a DEVICE_OBJECT at its start (see `at`).
    let device = unsafe { at::<DeviceObject>(block) };
    device.kind = IO_TYPE_DEVICE;
    device.size = (device_size + request.extension as usize) as u16;
    device.driver_object = request.driver;
    device.flags = DO_DEVICE_INITIALIZING
        | if path.is_some() {
            DO_DEVICE_HAS_NAME
        } else {
            0
        }
        | if request.exclusive { DO_EXCLUSIVE } else { 0 };
    device.characteristics = request.characteristics;
    device.device_extension = if request.extension > 0 {
        block + device_size as u32
    } else {
        0
    };
    device.device_type = request.device_type;
    device.stack_size = 1;
    device.alignment_requirement = 0;
    device.sector_size = match request.device_type {
        FILE_DEVICE_DISK | FILE_DEVICE_VIRTUAL_DISK => 512,
        FILE_DEVICE_CD_ROM => 2048,
        _ => 0,
    };
    device.device_object_extension = block + dope_at as u32;
    // SAFETY: the DEVOBJ_EXTENSION inside the block.
    let dope = unsafe { at::<DevObjExtension>(block + dope_at as u32) };
    dope.kind = IO_TYPE_DEVICE_OBJECT_EXTENSION;
    dope.size = size_of::<DevObjExtension>() as u16;
    dope.device_object = block;
    if volume {
        device.vpb = block + vpb_at as u32;
        // SAFETY: the VPB inside the block.
        let vpb = unsafe { at::<Vpb>(device.vpb) };
        vpb.kind = IO_TYPE_VPB;
        vpb.size = size_of::<Vpb>() as u16;
        vpb.real_device = block;
    }
    if let Some(path) = &mut path {
        if let Err(status) = crate::ob::locked(|directory| directory.name_device(path, block)) {
            // SAFETY: the device's block, just made, on no list and under no name.
            unsafe { release(block) };
            return Err(status);
        }
    }
    with_io(|_| {
        // SAFETY: the caller's contract: the driver's object.
        let driver = unsafe { at::<DriverObject>(request.driver) };
        device.next_device = driver.device_object;
        driver.device_object = block;
    });
    Ok(block)
}

/// The device off its driver's list, and its block given back, its VPB with it.
///
/// # Safety
///
/// `device` is a DEVICE_OBJECT [`create_device`] made, on its driver's list, under no name and
/// referenced by no open, which nothing uses again.
unsafe fn free_device(device: u32) {
    with_io(|_| {
        // SAFETY: the caller's contract: a device of the driver's.
        let object = unsafe { at::<DeviceObject>(device) };
        // SAFETY: its driver's object, which its devices keep (see `forget_driver`).
        let driver = unsafe { at::<DriverObject>(object.driver_object) };
        let mut link = &mut driver.device_object;
        let mut hops = 0;
        while *link != 0 && hops < 1024 {
            if *link == device {
                *link = object.next_device;
                break;
            }
            // SAFETY: a device on the driver's list.
            link = unsafe { &mut at::<DeviceObject>(*link).next_device };
            hops += 1;
        }
    });
    // SAFETY: the device's block, off every list now (its name went before it, the caller's
    // contract) and named by nothing more.
    unsafe { release(device) };
}

/// IoDeleteDevice: the name gone (ObMakeTemporaryObject), the device off its driver's list and
/// freed; while an open holds it, at its last close instead (DOE_DELETE_PENDING), staying listed
/// meanwhile so it holds the driver's unload, object and image, as IopCompleteUnloadOrDelete keeps
/// it. The name goes first, in a hold of the namespace's: an open that found it there referenced
/// the device in that hold ([`reference_device`]), so the check below counts it. The check and
/// mark are one step with [`dereference_device`]'s drop.
///
/// # Safety
///
/// `device` is a DEVICE_OBJECT [`create_device`] made and not deleted since: the driver's own,
/// unchecked, as Windows takes it.
pub unsafe fn delete_device(device: u32) {
    let unnamed =
        crate::ob::locked(|directory| directory.unname_io_object(ObjectType::Device, device));
    if let Some(followup) = unnamed {
        crate::ob::finish(followup);
    }
    let now = with_io(|_| {
        // SAFETY: the caller's contract: a device of the driver's.
        let object = unsafe { at::<DeviceObject>(device) };
        if object.reference_count > 0 {
            // SAFETY: its DEVOBJ_EXTENSION, in the device's block.
            let dope = unsafe { at::<DevObjExtension>(object.device_object_extension) };
            dope.extension_flags |= DOE_DELETE_PENDING;
            return false;
        }
        true
    });
    if now {
        // SAFETY: the caller's device, its name just removed and no open referencing it.
        unsafe { free_device(device) };
    }
}

/// A driver's name as the namespace walks it: STATUS_OBJECT_NAME_INVALID past the longest path.
fn path_of(units: &[u16]) -> Result<Name, NtStatus> {
    let mut path = Name::new();
    path.try_extend_from_slice(units)
        .map_err(|_| STATUS_OBJECT_NAME_INVALID)?;
    Ok(path)
}

/// IoCreateSymbolicLink: a permanent link at `link` to `target` (not looked at until an open
/// follows it), as ZwCreateSymbolicLinkObject with OBJ_PERMANENT makes it (see
/// [`crate::ob::Directory::name_link`]).
pub fn create_link(link: &[u16], target: &[u16]) -> Result<(), NtStatus> {
    let mut path = path_of(link)?;
    crate::ob::locked(|directory| directory.name_link(&mut path, target))
}

/// IoDeleteSymbolicLink: the link made temporary, and gone; STATUS_OBJECT_NAME_NOT_FOUND for a
/// name binding nothing, STATUS_OBJECT_TYPE_MISMATCH for one that is no link (see
/// [`crate::ob::Directory::unname_link`]).
pub fn delete_link(link: &[u16]) -> Result<(), NtStatus> {
    let mut path = path_of(link)?;
    if let Some(followup) = crate::ob::locked(|directory| directory.unname_link(&mut path))? {
        crate::ob::finish(followup);
    }
    Ok(())
}

/// A device an open holds a reference on: dropped, the reference goes
/// ([`dereference_device`]); a create takes it over ([`create`]).
pub struct Referenced(pub(super) Resolved);

impl Drop for Referenced {
    fn drop(&mut self) {
        // SAFETY: the device `reference` referenced for this open, the reference given back once.
        unsafe { dereference_device(self.0.device) };
    }
}

/// An open of the driver's device at `device`, which a name in `directory` holds (none:
/// STATUS_OBJECT_NAME_NOT_FOUND), referenced for it (its ReferenceCount, as IopParseDevice counts
/// it before IRP_MJ_CREATE), `rest` the rest of the open's name (past [`MAX_NAME`] units,
/// STATUS_OBJECT_NAME_INVALID). The caller holds the directory its look-up found the name in, so
/// the device's IoDeleteDevice, which takes the name away first, counts the reference. A device
/// still initializing, being deleted or whose driver's unload is pending is
/// STATUS_NO_SUCH_DEVICE, an exclusive one already open STATUS_ACCESS_DENIED ([`open_refusal`]).
pub fn reference_device(
    directory: &crate::ob::Directory,
    device: u32,
    rest: &[u16],
) -> Result<Referenced, NtStatus> {
    if !directory.names_device(device) {
        return Err(STATUS_OBJECT_NAME_NOT_FOUND);
    }
    let rest = ObName::of(rest).ok_or(STATUS_OBJECT_NAME_INVALID)?;
    with_io(|_| {
        // SAFETY: a named device (see `at`), as the held directory shows: a name goes before its
        // device's block does.
        let object = unsafe { at::<DeviceObject>(device) };
        // SAFETY: its DEVOBJ_EXTENSION.
        let dope = unsafe { at::<DevObjExtension>(object.device_object_extension) };
        if let Some(status) =
            open_refusal(object.flags, object.reference_count, dope.extension_flags)
        {
            return Err(status);
        }
        object.reference_count += 1;
        Ok(Referenced(Resolved { device, rest }))
    })
}

/// The FILE_DEVICE_* type of the device an open is of.
pub fn device_type(file: DeviceFile) -> u32 {
    open_of(file).map_or(0, |(_, device)| {
        // SAFETY: an open's device (see `at`): the open references it.
        unsafe { at::<DeviceObject>(device) }.device_type
    })
}

/// An open's reference on `device` dropped (IopDecrementDeviceObjectRef): with the last, a
/// device deleted meanwhile goes, and a pending unload of its driver runs once none of the
/// driver's devices is referenced any more ([`unload_due`]; on the drivers' stack, as the
/// System process's worker, as Windows 2000 runs it from the last close).
///
/// # Safety
///
/// `device` is a DEVICE_OBJECT an open referenced ([`reference_device`]), the reference this
/// drops given back once.
pub unsafe fn dereference_device(device: u32) {
    let (driver, last, flags) = with_io(|_| {
        // SAFETY: the caller's contract: a referenced device.
        let object = unsafe { at::<DeviceObject>(device) };
        object.reference_count -= 1;
        // SAFETY: its DEVOBJ_EXTENSION.
        let dope = unsafe { at::<DevObjExtension>(object.device_object_extension) };
        (
            object.driver_object,
            object.reference_count == 0,
            dope.extension_flags,
        )
    });
    if !last {
        return;
    }
    if flags & DOE_DELETE_PENDING != 0 {
        // SAFETY: a device deleted while open (its name gone, still listed), its last reference
        // just dropped.
        unsafe { free_device(device) };
    }
    if flags & DOE_UNLOAD_PENDING != 0 {
        serialized(|| {
            on_driver_stack(|| {
                let due = with_io(|io| {
                    // Another thread's unload may have run since the reference went: the
                    // driver is weighed only while it is still loaded.
                    let loaded = io
                        .drivers
                        .iter()
                        .flatten()
                        .any(|slot| slot.object == driver);
                    loaded && {
                        // SAFETY: the driver's object, loaded (see `at`).
                        let object = unsafe { at::<DriverObject>(driver) };
                        // SAFETY: its device list, read inside this step of the I/O manager's.
                        let devices = unsafe { weights(object.device_object) };
                        unload_due(&mut object.flags, devices)
                    }
                });
                if due {
                    // SAFETY: the driver's object, loaded (checked in the step above), its
                    // DriverUnload set (`unload_due`) and its unload due once, under the load
                    // lock.
                    unsafe { run_unload(driver) };
                }
            })
        });
    }
}

/// The devices on a driver's list from `first` (NextDevice), as an unload weighs each.
///
/// # Safety
///
/// `first` is 0 or the first DEVICE_OBJECT on a driver's list, and the list's devices stay
/// alive and listed while the iterator and its weights are used.
pub(super) unsafe fn weights(first: u32) -> impl Iterator<Item = UnloadWeight<'static>> {
    let mut device = first;
    let mut hops = 0;
    core::iter::from_fn(move || {
        if device == 0 || hops >= 1024 {
            return None;
        }
        hops += 1;
        // SAFETY: the caller's contract: a device on its driver's list.
        let object = unsafe { at::<DeviceObject>(device) };
        // SAFETY: its DEVOBJ_EXTENSION, in the device's block.
        let dope = unsafe { at::<DevObjExtension>(object.device_object_extension) };
        device = object.next_device;
        Some(UnloadWeight {
            references: object.reference_count,
            attached: object.attached_device != 0,
            extension_flags: &mut dope.extension_flags,
        })
    })
}
