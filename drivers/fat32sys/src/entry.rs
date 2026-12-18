//! DriverEntry: the image's entry point. Fills the driver object's dispatch table (the
//! IRP_MJ_FILE_SYSTEM_CONTROL entry), makes the file-system control device (a
//! FILE_DEVICE_DISK_FILE_SYSTEM device, unnamed) and registers it with the I/O manager
//! (IoRegisterFileSystem), so the mount packets reach the image's dispatch. Returns the status
//! for the loader's load: STATUS_SUCCESS, or IoCreateDevice's refusal (nothing registered).

use ddk::driver_model::{DriverObject, FILE_DEVICE_DISK_FILE_SYSTEM};
use ddk::irp::IRP_MJ_FILE_SYSTEM_CONTROL;
use ddk::status::{NtStatus, STATUS_SUCCESS};

use crate::imports::Kernel;

/// DriverEntry's work, over the kernel calls `kernel`: the dispatch table's file-system-control
/// entry set to `dispatch`, the control device made and registered. `driver_handle` is the
/// driver object's address, as IoCreateDevice takes it.
pub fn driver_entry<K: Kernel>(
    kernel: &mut K,
    driver_handle: u32,
    driver: &mut DriverObject,
    dispatch: u32,
) -> i32 {
    driver.major_function[IRP_MJ_FILE_SYSTEM_CONTROL as usize] = dispatch;
    let mut device = 0u32;
    let status = kernel.io_create_device(
        driver_handle,
        0,
        0,
        FILE_DEVICE_DISK_FILE_SYSTEM,
        0,
        false,
        &mut device,
    );
    if !NtStatus(status as u32).is_success() {
        return status;
    }
    kernel.io_register_file_system(device);
    STATUS_SUCCESS.0 as i32
}

// --- The image's entry (the kernel target) ------------------------------------------------------

/// Install the kernel's spine into the image's own copy of the ddk crate: the image links the
/// crate separately, so its spine starts empty (it allocates nothing) — and the shared crates'
/// reaches, a mount's sector-cache storage above all, go through it. The kernel hands its spine
/// over through `F2kKernelSpine` as the address of the static holding it (a fat pointer — the
/// spine and its vtable, both in the kernel's image, which the image reaches all the same: both
/// sides compile the same crate — a recorded seam).
#[cfg(target_arch = "x86")]
fn install_kernel_spine(kernel: &mut impl Kernel) {
    let slot = kernel.f2k_kernel_spine();
    if slot == 0 {
        return;
    }
    // SAFETY: a nonzero slot is the address of the kernel's spine static, which the boot hands
    // over at the load, before DriverEntry runs; it holds the kernel's spine reference, live for
    // the system's life (modules are never unloaded — a recorded seam).
    let spine = unsafe { *(slot as usize as *const &'static dyn ddk::spine::Spine) };
    ddk::spine::install(spine);
}

/// The image's DriverEntry(DriverObject, RegistryPath), called by the `.sys` loader with the
/// driver object it made for the image.
#[cfg(target_arch = "x86")]
pub extern "stdcall" fn driver_entry_image(driver: u32, _registry_path: u32) -> i32 {
    // The recorded seam: the registry path is null on the boot's load and unused.
    install_kernel_spine(&mut crate::imports::Imports);
    // SAFETY: the loader's contract: the DRIVER_OBJECT it made for this image, live for the call.
    let object = unsafe { &mut *(driver as *mut DriverObject) };
    driver_entry(
        &mut crate::imports::Imports,
        driver,
        object,
        crate::mount::fs_control_dispatch as *const () as usize as u32,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fake kernel: the calls it was made, and its answers.
    #[derive(Default)]
    struct Fake {
        created: Vec<(u32, u32, u32)>,
        registered: Vec<u32>,
        device: u32,
        status: i32,
    }

    impl Kernel for Fake {
        fn io_create_device(
            &mut self,
            driver: u32,
            extension: u32,
            name: u32,
            device_type: u32,
            _characteristics: u32,
            _exclusive: bool,
            out: &mut u32,
        ) -> i32 {
            self.created.push((driver, extension, device_type));
            let _ = name;
            *out = self.device;
            self.status
        }

        fn io_attach_device_to_device_stack(&mut self, _source: u32, _target: u32) -> u32 {
            0
        }

        fn io_register_file_system(&mut self, device: u32) {
            self.registered.push(device);
        }

        fn io_detach_device(&mut self, _device: u32) {}

        fn io_delete_device(&mut self, _device: u32) {}

        fn iof_complete_request(&mut self, _irp: u32, _boost: i8) {}

        fn f2k_boot_volume_device(&mut self) -> u32 {
            0
        }

        fn f2k_boot_partition_device(&mut self) -> u32 {
            0
        }

        fn f2k_kernel_spine(&mut self) -> u32 {
            0
        }

        fn f2k_set_mounted_volume(&mut self, _volume: *const core::ffi::c_void) {}
    }

    /// DriverEntry sets the dispatch table's file-system-control entry, makes the
    /// FILE_DEVICE_DISK_FILE_SYSTEM control device through IoCreateDevice and registers it;
    /// a refused device is returned as the status and nothing is registered.
    #[test]
    fn driver_entry_sets_the_dispatch_and_registers_the_control_device() {
        // SAFETY: the struct is plain integers; all zero is a valid driver object here.
        let mut driver: DriverObject = unsafe { core::mem::zeroed() };
        let mut kernel = Fake {
            device: 0xC0DE,
            status: STATUS_SUCCESS.0 as i32,
            ..Fake::default()
        };
        let status = driver_entry(&mut kernel, 0xD0, &mut driver, 0x1234);
        assert_eq!(status, STATUS_SUCCESS.0 as i32);
        assert_eq!(
            driver.major_function[IRP_MJ_FILE_SYSTEM_CONTROL as usize],
            0x1234
        );
        assert_eq!(
            kernel.created,
            [(0xD0, 0, FILE_DEVICE_DISK_FILE_SYSTEM)],
            "the control device, unnamed, of the disk-file-system type"
        );
        assert_eq!(kernel.registered, [0xC0DE]);

        // IoCreateDevice's refusal: the status comes back, nothing is registered.
        let mut driver: DriverObject = unsafe { core::mem::zeroed() };
        let mut kernel = Fake {
            status: -1,
            ..Fake::default()
        };
        let status = driver_entry(&mut kernel, 0xD0, &mut driver, 0x1234);
        assert_eq!(status, -1);
        assert!(kernel.registered.is_empty());
    }
}
