//! The general volume: the volume the file services run on — the loaded driver's when one
//! mounted one (handed over as a raw pointer through `F2kSetMountedVolume`), else the bootstrap
//! volume's ([`crate::fs::fat32::volume::with_boot_volume`], the in-kernel reader the boot keeps
//! for its own reads).
//!
//! The hand-over crosses the image boundary as a raw pointer (the recorded seam): both sides
//! compile the same `drivers/fat32` crate, so the kernel reads the loaded driver's mounted
//! `Volume` as its own. The two mounts of the same partition stay separate — separate FAT
//! caches, separate locks (the recorded seam) — so the general volume, when it is the loaded
//! driver's, is used under its own lock, beside the bootstrap volume's.
//!
//! The coherence rule for the two mounts: every file service reads through [`with_volume`]
//! (this module) — the program loader (`exec::loader`'s `read_program_file`, for both the
//! program images and kernel32's start thunk), the file and directory services, the section
//! mapper, the paging file, the log file, the shutdown, the fonts' boot load and the
//! exit-during-read check — so after the switch they all see the one current copy of each file
//! under the one lock. The readers that still reach the bootstrap volume directly are
//! deliberate, each read-only with respect to the switch: the IDE disk-smoke diagnostic
//! (`hw::ide::smoke`, which pins the boot volume's own sectors, FAT entries and CRCs),
//! `bugcheck::inaccessible_boot_device` (which queries the bootstrap mount's outcome for the
//! bugcheck status, on the halt path only), and the bootstrap mount itself
//! (`fat32::volume::mount_boot_volume`, run by the boot before the wiring). The boot wiring's
//! own fallback image read is not one of them: it goes through `nt::file` to this module, so
//! before the switch it reads the bootstrap volume through `with_volume`'s fallback. None of
//! the direct readers writes through the bootstrap volume after the switch, so the two caches
//! never diverge under a writer.
//!
//! The fail-safe is narrower than "any failure": a RETURNED failure at any wiring step leaves
//! the bootstrap reader serving (a boot without the loaded driver is normal); an image-internal
//! panic is not a returned failure — the image reports it on COM1 and halts (its panic handler),
//! so the boot stops loudly rather than silently.
//!
//! Recorded seam (follow-up, not fixed here): modules are never unloaded, so the handed-over
//! `Volume` pointer stays live for the system's life. Were unload ever added, it would have to
//! clear this module's hand-over word before the image unmaps — otherwise the loaded pointer
//! here would dangle.

// The pure core below is what the host tests pin; on target the state lives in the module's
// atomics and lock, and the core's items are kept regardless of use (as fsd.rs's are).
#![allow(dead_code)]

use crate::fs::fat32::volume::Volume;

/// Which volume the general volume is, as a pure seam (the host tests pin it): the bootstrap
/// volume's until a loaded driver's is handed over, then the loaded driver's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// The in-kernel bootstrap reader's volume.
    Bootstrap,
    /// The loaded driver's mounted volume.
    Loaded,
}

/// The general volume's state, over seams (the host tests pin it): the bootstrap volume's until
/// a loaded driver's mounted volume is handed over, then the loaded driver's.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GeneralVolume {
    loaded: u32,
}

impl GeneralVolume {
    /// No loaded driver's volume handed over: the bootstrap volume serves.
    pub const fn new() -> Self {
        GeneralVolume { loaded: 0 }
    }

    /// The loaded driver's mounted volume handed over (its raw pointer); 0 hands over none.
    pub fn serve_loaded(&mut self, volume: u32) {
        self.loaded = volume;
    }

    /// The loaded driver's mounted volume handed over, 0 when none.
    pub fn loaded(&self) -> u32 {
        self.loaded
    }

    /// Whether the general volume is the loaded driver's.
    pub fn is_loaded(&self) -> bool {
        self.loaded != 0
    }

    /// Which volume the general volume is: the bootstrap volume's until a loaded driver's is
    /// handed over, then the loaded driver's — the decision every `with_volume` reader follows.
    pub fn source(&self) -> Source {
        if self.is_loaded() {
            Source::Loaded
        } else {
            Source::Bootstrap
        }
    }
}

// --- On target: the hand-over's word, the general volume's lock, and the serve ------------------

#[cfg(target_arch = "x86")]
pub use target::*;

#[cfg(target_arch = "x86")]
mod target {
    use core::sync::atomic::{AtomicU32, Ordering};

    use super::*;
    use crate::block::lock::DeviceLock;

    /// The loaded driver's mounted volume, handed over as a raw pointer (0: none — the
    /// bootstrap volume serves).
    static LOADED: AtomicU32 = AtomicU32::new(0);

    /// The general volume's lock when it is the loaded driver's: serializes its users (its FAT
    /// cache is shared state), taken only inside a critical region — separate from the bootstrap
    /// volume's lock (the two mounts are separate, a recorded seam).
    static GENERAL_LOCK: DeviceLock<()> = DeviceLock::new(());

    /// The loaded driver's mounted volume handed over (the boot wiring calls this once, after
    /// the mount through the loaded driver); 0 hands over none.
    pub fn serve_loaded(volume: u32) {
        GENERAL_LOCK.init();
        LOADED.store(volume, Ordering::Release);
    }

    /// Whether the general volume is the loaded driver's.
    pub fn is_loaded() -> bool {
        LOADED.load(Ordering::Acquire) != 0
    }

    /// Run `body` on the general volume: the loaded driver's mounted volume when one was handed
    /// over, under its own lock inside a critical region; else the bootstrap volume's (under
    /// its own lock, through the spine). None when no volume is mounted.
    pub fn with_volume<R>(body: impl FnOnce(&mut Volume) -> R) -> Option<R> {
        let loaded = LOADED.load(Ordering::Acquire);
        if loaded == 0 {
            return crate::fs::fat32::volume::with_boot_volume(body);
        }
        let mut body = Some(body);
        let mut out = None;
        crate::process::threads::critical_region(|| {
            GENERAL_LOCK.with(|_| {
                // SAFETY: the handed-over pointer is the loaded driver's mounted `Volume`, live
                // for the system's life (modules are never unloaded — a recorded seam), read as
                // the kernel's own `Volume` (both sides compile the same crate — a recorded
                // seam), under the general volume's lock.
                out = Some(body.take().unwrap()(unsafe {
                    &mut *(loaded as *mut Volume)
                }));
            })
        });
        out
    }
}

// --- On host: the general volume a test sets, for the target's code paths the host tests drive --

#[cfg(all(not(target_arch = "x86"), test))]
pub use host::{set_general, with_volume};

#[cfg(all(not(target_arch = "x86"), test))]
mod host {
    use std::cell::RefCell;

    use super::*;

    thread_local! {
        /// The general volume the running test set (None: no volume is mounted). Per-thread, so
        /// the test runner's workers never share one.
        static GENERAL: RefCell<Option<Volume>> = RefCell::new(None);
    }

    /// Run `body` on the general volume the test set. The host has no bootstrap volume to fall
    /// back to (the target's fallback is `with_boot_volume`, which does not exist here), so the
    /// seam is the general volume alone — which is what pins the redirects to it: a reader
    /// reverted to `with_boot_volume` would not compile on host.
    pub fn with_volume<R>(body: impl FnOnce(&mut Volume) -> R) -> Option<R> {
        GENERAL.with(|general| general.borrow_mut().as_mut().map(|volume| body(volume)))
    }

    /// Set the general volume the host tests read through (None: no volume mounted).
    pub fn set_general(volume: Option<Volume>) {
        GENERAL.with(|general| *general.borrow_mut() = volume);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The general volume's state: the bootstrap volume's until a loaded driver's mounted
    /// volume is handed over, then the loaded driver's; a zero hand-over serves none.
    #[test]
    fn the_general_volume_is_the_loaded_drivers_once_handed_over() {
        let mut general = GeneralVolume::new();
        assert_eq!(general.loaded(), 0);
        assert!(!general.is_loaded());
        assert_eq!(general.source(), Source::Bootstrap);
        general.serve_loaded(0xC681_2340);
        assert_eq!(general.loaded(), 0xC681_2340);
        assert!(general.is_loaded());
        assert_eq!(general.source(), Source::Loaded);
        let mut none = GeneralVolume::new();
        none.serve_loaded(0);
        assert!(!none.is_loaded());
        assert_eq!(none.source(), Source::Bootstrap);
    }
}
