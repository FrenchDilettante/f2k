//! The file-system-control dispatch: the IRP_MJ_FILE_SYSTEM_CONTROL packets the mount flow
//! sends to the registered control device. The mount (IRP_MN_MOUNT_VOLUME) makes a volume
//! device object, attaches it to the boot volume's device, mounts the volume on the boot
//! partition's device, sets the packet's VPB, and hands the mounted volume back to the kernel
//! (F2kSetMountedVolume); the packet is completed with the mount's status. There is no
//! recognizer chain: only the mount is served (the recorded seam).

use core::ffi::c_void;

use ddk::block::BlockDevice;
#[cfg(target_arch = "x86")]
use ddk::driver_model::DeviceObject;
use ddk::driver_model::{IoStackLocation, Irp, Vpb};
use ddk::irp::IRP_MJ_FILE_SYSTEM_CONTROL;
use ddk::status::{
    NtStatus,
    STATUS_INVALID_DEVICE_REQUEST,
    STATUS_NO_SUCH_DEVICE,
    STATUS_SUCCESS,
    STATUS_UNSUCCESSFUL,
};
use fat32::volume::Volume;

use crate::imports::Kernel;

/// IRP_MN_MOUNT_VOLUME: the mount packet's minor code.
pub const IRP_MN_MOUNT_VOLUME: u8 = 0x01;

/// IO_NO_INCREMENT: the priority boost a completion grants none.
pub const IO_NO_INCREMENT: i8 = 0;

/// The dispatch's work, over the kernel calls `kernel` and the packet's structures: the mount's
/// status (or the refusal's) is the IRP's status, the IRP completed, and the dispatch's return.
/// `driver_object` is the control device's driver object (the image's), `irp` its handle for the
/// completion, `vpb` the packet's Parameters.MountVolume.Vpb, `partition` the boot partition's
/// block device.
pub fn file_system_control<K: Kernel>(
    kernel: &mut K,
    driver_object: u32,
    irp: u32,
    packet: &mut Irp,
    location: &IoStackLocation,
    vpb: &mut Vpb,
    partition: Option<&'static dyn BlockDevice>,
) -> i32 {
    let status = if location.major_function != IRP_MJ_FILE_SYSTEM_CONTROL {
        STATUS_INVALID_DEVICE_REQUEST
    } else if location.minor_function == IRP_MN_MOUNT_VOLUME {
        mount(kernel, driver_object, vpb, partition)
    } else {
        // IRP_MN_VERIFY_VOLUME / IRP_MN_LOAD_FILE_SYSTEM: no recognizer chain (the recorded
        // seam) — the mount goes straight to the registered file systems.
        STATUS_INVALID_DEVICE_REQUEST
    };
    packet.io_status_status = status.0 as i32;
    packet.io_status_information = 0;
    kernel.iof_complete_request(irp, IO_NO_INCREMENT);
    status.0 as i32
}

/// The mount: the volume device object made and attached to the boot volume's device, the
/// volume mounted on the boot partition's device, the VPB's device set, the mounted volume
/// handed back. Whatever target the packet named, the mount is on the boot partition's device
/// (the recorded seam: the boot creates the target itself — no storage class driver yet).
fn mount<K: Kernel>(
    kernel: &mut K,
    driver_object: u32,
    vpb: &mut Vpb,
    partition: Option<&'static dyn BlockDevice>,
) -> NtStatus {
    let target = kernel.f2k_boot_volume_device();
    let Some(device) = partition else {
        return STATUS_NO_SUCH_DEVICE;
    };
    if target == 0 {
        return STATUS_NO_SUCH_DEVICE;
    }
    let mut volume_device = 0u32;
    let status = kernel.io_create_device(
        driver_object,
        0,
        0,
        ddk::driver_model::FILE_DEVICE_DISK_FILE_SYSTEM,
        0,
        false,
        &mut volume_device,
    );
    if !NtStatus(status as u32).is_success() {
        return NtStatus(status as u32);
    }
    // From here the VDO is the driver's: every error path takes it back — detach it when it is
    // attached, then delete it, so no device object leaks (as Windows takes the VDO back).
    if kernel.io_attach_device_to_device_stack(volume_device, target) == 0 {
        // Attached already: cannot happen for a fresh device object.
        kernel.io_delete_device(volume_device);
        return STATUS_UNSUCCESSFUL;
    }
    match Volume::mount(device) {
        Ok(volume) => {
            vpb.device_object = volume_device;
            let mounted = store_mounted(volume);
            kernel.f2k_set_mounted_volume(mounted);
            STATUS_SUCCESS
        }
        Err(error) => {
            kernel.io_detach_device(volume_device);
            kernel.io_delete_device(volume_device);
            error.status()
        }
    }
}

// --- The mounted volume (kept for the system's life: modules are never unloaded) ----------------

#[cfg(target_arch = "x86")]
static mut MOUNTED: Option<Volume> = None;

/// Keep the mounted volume and hand its address back.
#[cfg(target_arch = "x86")]
fn store_mounted(volume: Volume) -> *const c_void {
    // SAFETY: the load and the mount run single-threaded in the boot (a recorded seam), so this
    // write is the only one, and the volume stays for the system's life: the pointer handed back
    // stays valid.
    unsafe {
        MOUNTED = Some(volume);
        match &*core::ptr::addr_of!(MOUNTED) {
            Some(mounted) => mounted as *const Volume as *const c_void,
            None => core::ptr::null(),
        }
    }
}

/// The mounted volume on the host, where the tests read it.
#[cfg(not(target_arch = "x86"))]
static MOUNTED: std::sync::Mutex<Option<Volume>> = std::sync::Mutex::new(None);

/// Keep the mounted volume and hand its address back.
#[cfg(not(target_arch = "x86"))]
fn store_mounted(volume: Volume) -> *const c_void {
    let mut held = MOUNTED.lock().unwrap();
    *held = Some(volume);
    // The static outlives the guard, so the pointer stays valid.
    held.as_ref().unwrap() as *const Volume as *const c_void
}

/// Whether a volume is mounted (the host tests read it).
#[cfg(all(test, not(target_arch = "x86")))]
fn mounted() -> bool {
    MOUNTED.lock().unwrap().is_some()
}

/// The boot partition's block device, read from the kernel's hand-over slot at `slot`
/// (`F2kBootPartitionDevice`'s answer): none when the boot handed over none (0).
///
/// # Safety
///
/// A nonzero `slot` is the kernel's hand-over slot, which the boot set before it handed over
/// the boot volume's device — so before any mount ran (the load and the mount run
/// single-threaded in the boot, a recorded seam). Both sides compile the same `drivers/ddk`
/// crate, so the slot's fat pointer (the device and its vtable, both in the kernel's image,
/// which the loaded image reaches all the same) reads as a `&dyn BlockDevice` here. A `usize`
/// address: the target is 32-bit, where it is the export's `u32` whole; the host tests read
/// through it at full width.
unsafe fn boot_partition(slot: usize) -> Option<&'static dyn BlockDevice> {
    if slot == 0 {
        return None;
    }
    // SAFETY: the caller's contract: a nonzero slot is the kernel's hand-over slot, set before
    // any mount ran (see the function's notes).
    Some(unsafe { *(slot as *const &'static dyn BlockDevice) })
}

// --- The image's dispatch (the kernel target) ---------------------------------------------------

/// The dispatch the control device's IRP_MJ_FILE_SYSTEM_CONTROL packets reach (its address is
/// the driver object's MajorFunction entry DriverEntry sets).
#[cfg(target_arch = "x86")]
pub extern "stdcall" fn fs_control_dispatch(device: u32, irp: u32) -> i32 {
    // SAFETY: the I/O manager's contract: the control device and the IRP it sent, live for the
    // call, unchecked as Windows takes a driver's pointers.
    let packet = unsafe { &mut *(irp as *mut Irp) };
    // SAFETY: as above: the IRP's current stack location.
    let location = unsafe { &*(packet.current_stack_location as *const IoStackLocation) };
    // SAFETY: as above: the mount packet's VPB (Parameters.MountVolume.Vpb).
    let vpb = unsafe { &mut *(location.parameters[0] as *mut Vpb) };
    // SAFETY: as above: the control device; its driver object is the image's.
    let driver_object = unsafe { (*(device as *const DeviceObject)).driver_object };
    // The boot partition's block device, from the kernel's hand-over slot (the image links no
    // spine of its own: the slot is how the boot hands the partition over).
    let partition =
        unsafe { boot_partition(crate::imports::Imports.f2k_boot_partition_device() as usize) };
    file_system_control(
        &mut crate::imports::Imports,
        driver_object,
        irp,
        packet,
        location,
        vpb,
        partition,
    )
}

#[cfg(test)]
mod tests {
    use ddk::memory::MemoryDisk;
    use ddk::status::STATUS_UNRECOGNIZED_VOLUME;
    use fat32::fixtures::built_volume;

    use super::*;
    use crate::imports::Kernel;

    /// A fake kernel: the calls it was made, and its answers.
    struct Fake {
        created: Vec<u32>,
        attached: Vec<(u32, u32)>,
        detached: Vec<u32>,
        deleted: Vec<u32>,
        handed: Vec<*const c_void>,
        completed: Vec<u32>,
        boot_device: u32,
        volume_device: u32,
        create_status: i32,
        attach_answer: u32,
    }

    impl Fake {
        fn claiming(boot_device: u32) -> Fake {
            Fake {
                created: Vec::new(),
                attached: Vec::new(),
                detached: Vec::new(),
                deleted: Vec::new(),
                handed: Vec::new(),
                completed: Vec::new(),
                boot_device,
                volume_device: 0x9000,
                create_status: STATUS_SUCCESS.0 as i32,
                attach_answer: boot_device,
            }
        }
    }

    impl Kernel for Fake {
        fn io_create_device(
            &mut self,
            _driver: u32,
            _extension: u32,
            _name: u32,
            _device_type: u32,
            _characteristics: u32,
            _exclusive: bool,
            out: &mut u32,
        ) -> i32 {
            self.created.push(self.volume_device);
            *out = self.volume_device;
            self.create_status
        }

        fn io_attach_device_to_device_stack(&mut self, source: u32, target: u32) -> u32 {
            self.attached.push((source, target));
            self.attach_answer
        }

        fn io_register_file_system(&mut self, _device: u32) {}

        fn io_detach_device(&mut self, device: u32) {
            self.detached.push(device);
        }

        fn io_delete_device(&mut self, device: u32) {
            self.deleted.push(device);
        }

        fn iof_complete_request(&mut self, irp: u32, _boost: i8) {
            self.completed.push(irp);
        }

        fn f2k_boot_volume_device(&mut self) -> u32 {
            self.boot_device
        }

        fn f2k_boot_partition_device(&mut self) -> u32 {
            0
        }

        fn f2k_kernel_spine(&mut self) -> u32 {
            0
        }

        fn f2k_set_mounted_volume(&mut self, volume: *const c_void) {
            self.handed.push(volume);
        }
    }

    /// The packet: an IRP_MJ_FILE_SYSTEM_CONTROL / minor `minor` mount packet naming `vpb` and
    /// `target`, with its stack location, and the IRP holding it.
    fn packet(minor: u8, vpb: u32, target: u32) -> (Irp, IoStackLocation) {
        // SAFETY: the structs are plain integers; all zero is a valid packet here.
        let mut packet: Irp = unsafe { core::mem::zeroed() };
        packet.io_status_status = -1;
        let mut location = IoStackLocation::default();
        location.major_function = IRP_MJ_FILE_SYSTEM_CONTROL;
        location.minor_function = minor;
        location.parameters = [vpb, target, 0, 0];
        (packet, location)
    }

    /// A mount claims the boot volume: the volume device made and attached to the boot volume's
    /// device, the volume mounted on the partition, the VPB set, the mounted volume handed back,
    /// the IRP completed with STATUS_SUCCESS.
    #[test]
    fn a_mount_claims_the_boot_volume() {
        let mut vpb: Vpb = unsafe { core::mem::zeroed() };
        let (mut irp, location) = packet(IRP_MN_MOUNT_VOLUME, 0x5678, 0x1111);
        let mut kernel = Fake::claiming(0xB001);
        let status = file_system_control(
            &mut kernel,
            0xD0,
            0x1000,
            &mut irp,
            &location,
            &mut vpb,
            Some(built_volume(2)),
        );
        assert_eq!(status, STATUS_SUCCESS.0 as i32);
        assert_eq!(irp.io_status_status, STATUS_SUCCESS.0 as i32);
        assert_eq!(irp.io_status_information, 0);
        assert_eq!(kernel.completed, [0x1000], "the IRP is completed");
        assert_eq!(kernel.created, [0x9000], "the volume device object is made");
        assert_eq!(
            kernel.attached,
            [(0x9000, 0xB001)],
            "attached to the boot volume's device, whatever the packet named"
        );
        assert_eq!(vpb.device_object, 0x9000, "the VPB names the volume device");
        assert_eq!(kernel.handed.len(), 1, "the mounted volume is handed back");
        assert!(!kernel.handed[0].is_null());
        assert!(mounted(), "the volume stays mounted");
        assert!(
            kernel.detached.is_empty(),
            "a claimed mount keeps its VDO attached"
        );
        assert!(kernel.deleted.is_empty(), "a claimed mount keeps its VDO");
    }

    /// The mount's refusals: no boot volume device or no partition (STATUS_NO_SUCH_DEVICE, no
    /// device made); a device holding no FAT32 volume (STATUS_UNRECOGNIZED_VOLUME, the volume
    /// device made and attached but nothing handed back, the VPB untouched); a packet that is
    /// not a mount (STATUS_INVALID_DEVICE_REQUEST, completed, nothing made).
    #[test]
    fn the_mounts_refusals() {
        let mut vpb: Vpb = unsafe { core::mem::zeroed() };
        let (mut irp, location) = packet(IRP_MN_MOUNT_VOLUME, 0x5678, 0x1111);
        // No boot volume device.
        let mut kernel = Fake::claiming(0);
        let status = file_system_control(
            &mut kernel,
            0xD0,
            1,
            &mut irp,
            &location,
            &mut vpb,
            Some(built_volume(2)),
        );
        assert_eq!(status, STATUS_NO_SUCH_DEVICE.0 as i32);
        assert!(kernel.created.is_empty());
        assert_eq!(kernel.completed, [1]);
        // No partition to mount.
        let mut kernel = Fake::claiming(0xB001);
        let status = file_system_control(&mut kernel, 0xD0, 2, &mut irp, &location, &mut vpb, None);
        assert_eq!(status, STATUS_NO_SUCH_DEVICE.0 as i32);
        assert!(kernel.created.is_empty());
        // A device holding no FAT32 volume: the VDO was attached, so it is detached and
        // deleted — no leaked device object.
        let disk: &'static MemoryDisk = Box::leak(Box::new(MemoryDisk::patterned(64)));
        let mut kernel = Fake::claiming(0xB001);
        let status = file_system_control(
            &mut kernel,
            0xD0,
            3,
            &mut irp,
            &location,
            &mut vpb,
            Some(disk),
        );
        assert_eq!(status, STATUS_UNRECOGNIZED_VOLUME.0 as i32);
        assert_eq!(kernel.created, [0x9000], "the volume device was made");
        assert!(kernel.handed.is_empty(), "nothing is handed back");
        assert_eq!(vpb.device_object, 0, "the VPB is untouched");
        assert_eq!(kernel.detached, [0x9000], "the attached VDO is detached");
        assert_eq!(kernel.deleted, [0x9000], "the VDO is deleted");
        assert_eq!(kernel.completed, [3]);
        // An attach refused (the VDO not attached): deleted without a detach.
        let mut kernel = Fake {
            attach_answer: 0,
            ..Fake::claiming(0xB001)
        };
        let status = file_system_control(
            &mut kernel,
            0xD0,
            5,
            &mut irp,
            &location,
            &mut vpb,
            Some(built_volume(2)),
        );
        assert_eq!(status, STATUS_UNSUCCESSFUL.0 as i32);
        assert!(
            kernel.detached.is_empty(),
            "nothing was attached, so no detach"
        );
        assert_eq!(kernel.deleted, [0x9000], "the VDO is deleted");
        assert_eq!(kernel.completed, [5]);
        // Not a mount packet.
        let (mut irp, location) = packet(0x02, 0x5678, 0x1111);
        let mut kernel = Fake::claiming(0xB001);
        let status = file_system_control(
            &mut kernel,
            0xD0,
            4,
            &mut irp,
            &location,
            &mut vpb,
            Some(built_volume(2)),
        );
        assert_eq!(status, STATUS_INVALID_DEVICE_REQUEST.0 as i32);
        assert!(kernel.created.is_empty());
        assert_eq!(kernel.completed, [4], "the packet is still completed");
    }

    /// The boot partition read from the kernel's hand-over slot: the device reference the slot
    /// holds, and none for a zero address (the boot handed over none).
    #[test]
    fn the_boot_partition_is_read_from_the_hand_over_slot() {
        let disk: &'static MemoryDisk = Box::leak(Box::new(MemoryDisk::patterned(64)));
        let device: &'static dyn BlockDevice = disk;
        let slot: &'static &'static dyn BlockDevice = Box::leak(Box::new(device));
        let read = unsafe { boot_partition(slot as *const _ as usize) }
            .expect("the slot holds the device");
        assert!(core::ptr::eq(read, device));
        assert!(unsafe { boot_partition(0) }.is_none());
    }
}
