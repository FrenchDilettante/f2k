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

/// Install the kernel's spine. Once, by the boot's block scan; later calls do nothing.
pub fn install() {
    if INSTALLED.swap(true, Ordering::AcqRel) {
        return;
    }
    VOLUME_LOCK.init();
    ddk::spine::install(&SPINE);
}
