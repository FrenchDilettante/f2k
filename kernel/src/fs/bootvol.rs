//! The bootstrap reader's glue: the kernel's spine, installed for the shared driver crates
//! (the `drivers/fat32` one the kernel links as `fs::fat32`) so they can reach the kernel's block
//! registry, pool and volume lock without depending on the kernel crate — the same crate a loaded
//! driver image links against its own imports.
//!
//! Installed by the boot's block-device scan ([`crate::block::registry::boot_scan`]), which every
//! boot that mounts a volume runs first; until then the spine answers empty (no devices, no pool).

use core::sync::atomic::{AtomicBool, Ordering};

use ddk::spine::Spine;

use crate::block::lock::DeviceLock;
use crate::block::registry::registry;
use crate::block::BlockDevice;

/// The volume's lock: serializes the boot volume's users (its FAT cache is shared state), taken
/// only inside a critical region.
static VOLUME_LOCK: DeviceLock = DeviceLock::new(());

/// The kernel's spine: the boot volume's device (the USB key's partition when a mass-storage LUN
/// is registered), the nonpaged pool, and the volume lock under a critical region.
struct KernelSpine;

impl Spine for KernelSpine {
    /// The boot volume's device: the key's partition when the scan registered a USB
    /// mass-storage LUN, else the first registered partition ([`Registry::boot_volume`]).
    fn first_partition(&self) -> Option<&'static dyn BlockDevice> {
        registry().boot_volume()
    }

    fn pool_allocate(&self, bytes: usize) -> Option<&'static mut [u8]> {
        crate::mem::pool::allocate(bytes).map(|block| block.leak())
    }

    fn with_volume_lock(&self, body: &mut dyn FnMut()) {
        crate::process::threads::critical_region(|| VOLUME_LOCK.with(|_| body()))
    }
}

static SPINE: KernelSpine = KernelSpine;
static INSTALLED: AtomicBool = AtomicBool::new(false);

/// The kernel's spine as a fat pointer in a static, for a loaded driver image: the image links
/// its own copy of the `drivers/ddk` crate, whose spine starts empty (it allocates nothing), so
/// the boot hands the kernel's over — `F2kKernelSpine` answers this static's address — for the
/// image to install into its own copy at its `DriverEntry`. The shared crates' reaches (a
/// mount's sector-cache storage above all) then find the kernel's pool and volume lock, as the
/// kernel's own copy's do (both sides compile the same crate — a recorded seam).
pub static KERNEL_SPINE: &dyn Spine = &SPINE;

/// Install the kernel's spine. Once, by the boot's block scan; later calls do nothing.
pub fn install() {
    if INSTALLED.swap(true, Ordering::AcqRel) {
        return;
    }
    VOLUME_LOCK.init();
    ddk::spine::install(&SPINE);
}
