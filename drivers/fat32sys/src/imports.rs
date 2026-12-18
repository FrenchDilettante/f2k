//! The kernel calls a loaded driver image makes, through its import slots: the `F2K_IAT` array
//! the link carries (one dword per import the spec lists, in its order, zero until the `.sys`
//! loader snaps the imports at the load) and the wrappers that call through a slot.
//!
//! On the kernel target [`Imports`] serves the [`Kernel`] calls by the slots; the host tests'
//! fakes answer them directly, so the driver's logic runs against them.

#[cfg(target_arch = "x86")]
use crate::iat::*;

/// The kernel calls the image makes: the entry points of `exports.toml`, as the kernel's image
/// exports them by name (ntoskrnl.exe's export directory, or the HAL's name table).
pub trait Kernel {
    /// IoCreateDevice(DriverObject, DeviceExtensionSize, DeviceName, DeviceType,
    /// DeviceCharacteristics, Exclusive, &DeviceObject): the status; the device made in `out`.
    fn io_create_device(
        &mut self,
        driver: u32,
        extension: u32,
        name: u32,
        device_type: u32,
        characteristics: u32,
        exclusive: bool,
        out: &mut u32,
    ) -> i32;

    /// IoAttachDeviceToDeviceStack(SourceDevice, TargetDevice): the device the source is now
    /// attached to (the top of the target's stack), 0 when it is attached already.
    fn io_attach_device_to_device_stack(&mut self, source: u32, target: u32) -> u32;

    /// IoRegisterFileSystem(DeviceObject): the file system's control device on the registry.
    fn io_register_file_system(&mut self, device: u32);

    /// IoDetachDevice(DeviceObject): the device unlinked from the stack it is attached to.
    fn io_detach_device(&mut self, device: u32);

    /// IoDeleteDevice(DeviceObject): the device deleted.
    fn io_delete_device(&mut self, device: u32);

    /// IofCompleteRequest(Irp, PriorityBoost): the IRP completed.
    fn iof_complete_request(&mut self, irp: u32, boost: i8);

    /// F2kBootVolumeDevice(): the boot volume's device object handed to a loaded file system.
    fn f2k_boot_volume_device(&mut self) -> u32;

    /// F2kBootPartitionDevice(): the address of the boot partition's hand-over slot, which
    /// holds the partition's block device reference for the image to read; 0 when the boot set
    /// none.
    fn f2k_boot_partition_device(&mut self) -> u32;

    /// F2kKernelSpine(): the address of the static holding the kernel's spine as a fat pointer,
    /// which the image installs into its own copy of the ddk crate at its DriverEntry (the
    /// image's copy starts empty — it links the crate separately); 0 when the boot handed over
    /// none.
    fn f2k_kernel_spine(&mut self) -> u32;

    /// F2kSetMountedVolume(Volume): the volume a loaded file system mounted, handed back to the
    /// kernel (a raw pointer across the image boundary).
    fn f2k_set_mounted_volume(&mut self, volume: *const core::ffi::c_void);
}

// --- The image's import slots (the kernel target) ---------------------------------------------

/// The import address table: one slot per import the spec lists, in its order. Zero in the file;
/// the `.sys` loader writes each import's resolved address into its slot before DriverEntry
/// runs, and the image's calls read the slot at the call.
#[cfg(target_arch = "x86")]
#[no_mangle]
static mut F2K_IAT: [u32; IAT_LEN] = [0; IAT_LEN];

/// The image's calls, through the import slots.
#[cfg(target_arch = "x86")]
pub struct Imports;

#[cfg(target_arch = "x86")]
impl Imports {
    /// The routine in the slot `index`: the address the loader snapped into it.
    ///
    /// # Safety
    ///
    /// The load has snapped the image's imports (the loader resolves them before it calls
    /// DriverEntry), so the slot holds the entry point's address.
    unsafe fn slot(index: usize) -> usize {
        // SAFETY: the caller's contract: the slot was snapped at the load.
        unsafe { core::ptr::read(core::ptr::addr_of!(F2K_IAT[index])) as usize }
    }
}

#[cfg(target_arch = "x86")]
use ddk::driver_model::{DevObjExtension, DeviceObject};

#[cfg(target_arch = "x86")]
impl Kernel for Imports {
    fn io_create_device(
        &mut self,
        driver: u32,
        extension: u32,
        name: u32,
        device_type: u32,
        characteristics: u32,
        exclusive: bool,
        out: &mut u32,
    ) -> i32 {
        type Routine = unsafe extern "stdcall" fn(u32, u32, u32, u32, u32, u8, *mut u32) -> i32;
        // SAFETY: the slot was snapped at the load: it holds IoCreateDevice's address.
        let routine: Routine = unsafe { core::mem::transmute(Imports::slot(IAT_IOCREATEDEVICE)) };
        // SAFETY: the export's contract: the driver's own DRIVER_OBJECT and out parameter,
        // unchecked as Windows takes them.
        unsafe {
            routine(
                driver,
                extension,
                name,
                device_type,
                characteristics,
                u8::from(exclusive),
                out,
            )
        }
    }

    fn io_attach_device_to_device_stack(&mut self, source: u32, target: u32) -> u32 {
        type Routine = unsafe extern "stdcall" fn(u32, u32) -> u32;
        // SAFETY: the slot was snapped at the load.
        let routine: Routine =
            unsafe { core::mem::transmute(Imports::slot(IAT_IOATTACHDEVICETODEVICESTACK)) };
        // SAFETY: the export's contract: the driver's DEVICE_OBJECTs, unchecked as above.
        unsafe { routine(source, target) }
    }

    fn io_register_file_system(&mut self, device: u32) {
        type Routine = unsafe extern "stdcall" fn(u32);
        // SAFETY: the slot was snapped at the load.
        let routine: Routine =
            unsafe { core::mem::transmute(Imports::slot(IAT_IOREGISTERFILESYSTEM)) };
        // SAFETY: the export's contract: the driver's device object, unchecked as above.
        unsafe { routine(device) }
    }

    fn io_detach_device(&mut self, device: u32) {
        // The kernel's IoDetachDevice is catalogued, not exported yet (kernel/exports.toml), so
        // the unlink is done here over the shared layout: the link the attach made is one-way,
        // from the source device (AttachedDevice) and its extension (AttachedTo) to the top of
        // the target's stack.
        // SAFETY: the driver's own DEVICE_OBJECT, made by IoCreateDevice and not deleted yet.
        let object = unsafe { &mut *(device as *mut DeviceObject) };
        object.attached_device = 0;
        // SAFETY: its DEVOBJ_EXTENSION, in its block (the create made it).
        let extension = unsafe { &mut *(object.device_object_extension as *mut DevObjExtension) };
        extension.attached_to = 0;
    }

    fn io_delete_device(&mut self, device: u32) {
        type Routine = unsafe extern "stdcall" fn(u32);
        // SAFETY: the slot was snapped at the load.
        let routine: Routine = unsafe { core::mem::transmute(Imports::slot(IAT_IODELETEDEVICE)) };
        // SAFETY: the export's contract: the driver's device object, unchecked as above.
        unsafe { routine(device) }
    }

    fn iof_complete_request(&mut self, irp: u32, boost: i8) {
        // IofCompleteRequest is fastcall (the DDK's IoCompleteRequest is the macro over it).
        type Routine = unsafe extern "fastcall" fn(u32, i8);
        // SAFETY: the slot was snapped at the load.
        let routine: Routine =
            unsafe { core::mem::transmute(Imports::slot(IAT_IOFCOMPLETEREQUEST)) };
        // SAFETY: the export's contract: the IRP the I/O manager sent, live for the call.
        unsafe { routine(irp, boost) }
    }

    fn f2k_boot_volume_device(&mut self) -> u32 {
        type Routine = unsafe extern "stdcall" fn() -> u32;
        // SAFETY: the slot was snapped at the load.
        let routine: Routine =
            unsafe { core::mem::transmute(Imports::slot(IAT_F2KBOOTVOLUMEDEVICE)) };
        // SAFETY: the export's contract: no arguments.
        unsafe { routine() }
    }

    fn f2k_boot_partition_device(&mut self) -> u32 {
        type Routine = unsafe extern "stdcall" fn() -> u32;
        // SAFETY: the slot was snapped at the load.
        let routine: Routine =
            unsafe { core::mem::transmute(Imports::slot(IAT_F2KBOOTPARTITIONDEVICE)) };
        // SAFETY: the export's contract: no arguments.
        unsafe { routine() }
    }

    fn f2k_kernel_spine(&mut self) -> u32 {
        type Routine = unsafe extern "stdcall" fn() -> u32;
        // SAFETY: the slot was snapped at the load.
        let routine: Routine = unsafe { core::mem::transmute(Imports::slot(IAT_F2KKERNELSPINE)) };
        // SAFETY: the export's contract: no arguments.
        unsafe { routine() }
    }

    fn f2k_set_mounted_volume(&mut self, volume: *const core::ffi::c_void) {
        type Routine = unsafe extern "stdcall" fn(u32);
        // SAFETY: the slot was snapped at the load.
        let routine: Routine =
            unsafe { core::mem::transmute(Imports::slot(IAT_F2KSETMOUNTEDVOLUME)) };
        // SAFETY: the export's contract: the volume pointer, unchecked as above.
        unsafe { routine(volume as u32) }
    }
}
