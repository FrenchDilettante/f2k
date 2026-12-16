//! The kernel's spine as a driver crate sees it: the hooks the kernel installs at boot so the
//! shared driver crates can reach its block registry, its pool and its locking — on the kernel
//! target only, where the crate is linked into the kernel image and cannot depend on the kernel
//! crate itself. A driver image links the same crate against its own imports instead.
//!
//! The hooks are installed once, by the boot, before any driver crate runs ([`install`]); until
//! then [`spine`] answers with the empty spine, which finds no devices and allocates nothing.

use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicBool, Ordering};

use crate::block::BlockDevice;

/// The kernel's services a driver crate reaches on the kernel target.
pub trait Spine: Sync {
    /// The first registered partition's device, if the boot's scan registered one.
    fn first_partition(&self) -> Option<&'static dyn BlockDevice>;

    /// `bytes` from the kernel's pool, leaked for the system's life; none when the pool has no
    /// room.
    fn pool_allocate(&self, bytes: usize) -> Option<&'static mut [u8]>;

    /// Run `body` holding the volume lock, inside a critical region: the whole use of a mounted
    /// volume — the lock and the drive's commands under it — is one critical region of the
    /// running thread, as the kernel's own users of the volume hold it. The body's answer, if it
    /// has one, travels in its captures: the hook itself returns nothing, so the trait stays
    /// dyn-compatible.
    fn with_volume_lock(&self, body: &mut dyn FnMut());
}

/// The spine before the kernel installs one: no devices, no pool, no serialization. Reached only
/// on a boot that never ran the block scan, which no boot that mounts a volume does.
struct EmptySpine;

impl Spine for EmptySpine {
    fn first_partition(&self) -> Option<&'static dyn BlockDevice> {
        None
    }

    fn pool_allocate(&self, _bytes: usize) -> Option<&'static mut [u8]> {
        None
    }

    fn with_volume_lock(&self, body: &mut dyn FnMut()) {
        body()
    }
}

static EMPTY: EmptySpine = EmptySpine;

/// The installed spine, written once by [`install`] and read under the flag's acquire/release
/// pairing (the flag is set only after the pointer is stored).
struct OnceSpine {
    set: AtomicBool,
    ptr: UnsafeCell<Option<&'static dyn Spine>>,
}

// SAFETY: `install` writes the pointer once, while the flag is still clear, and only then
// publishes it with a release store of the flag; `get` reads the pointer only after an acquire
// load of the flag sees it set. The release/acquire pairing on the flag orders the pointer store
// before every read of the pointer, so no reader can observe it mid-write.
unsafe impl Sync for OnceSpine {}

impl OnceSpine {
    const fn new() -> Self {
        OnceSpine {
            set: AtomicBool::new(false),
            ptr: UnsafeCell::new(None),
        }
    }

    fn install(&self, spine: &'static dyn Spine) {
        // SAFETY: the flag is still clear, and a reader touches the pointer only after an
        // acquire load of the flag sees it set — which only the release store below can do — so
        // no reader can be loading the pointer while it is written here.
        unsafe { *self.ptr.get() = Some(spine) };
        // Publish the pointer stored above: the release half of the exchange pairs with the
        // readers' acquire load of the flag.
        assert!(
            self.set
                .compare_exchange(false, true, Ordering::Release, Ordering::Relaxed)
                .is_ok(),
            "the kernel's spine installed twice"
        );
    }

    fn get(&self) -> Option<&'static dyn Spine> {
        if self.set.load(Ordering::Acquire) {
            // SAFETY: the flag is set, so `install` has finished storing the reference before
            // its release store of the flag (release/acquire pairing); the option is `Copy`, so
            // reading it out is sound.
            unsafe { *self.ptr.get() }
        } else {
            None
        }
    }
}

static SPINE: OnceSpine = OnceSpine::new();

/// Install the kernel's spine. Once, at boot; a second install is a kernel configuration fault.
pub fn install(spine: &'static dyn Spine) {
    SPINE.install(spine);
}

/// The installed spine, or the empty one before the boot installs it.
pub fn spine() -> &'static dyn Spine {
    SPINE.get().unwrap_or(&EMPTY)
}

/// State a driver crate keeps behind the spine's volume lock: a mounted volume, a mount's
/// outcome. Every reach goes through [`Spine::with_volume_lock`], which the kernel serves with
/// the lock held, so the cell needs no locking of its own.
pub struct SpineCell<T> {
    value: UnsafeCell<T>,
}

// SAFETY: the value is reached only through `get`, which the caller runs under the spine's volume
// lock — the one lock that serializes every reach. `T: Send`: the value moves between the threads
// that hold the lock in turn.
unsafe impl<T: Send> Sync for SpineCell<T> {}

impl<T> SpineCell<T> {
    /// A cell holding `value`.
    pub const fn new(value: T) -> Self {
        SpineCell {
            value: UnsafeCell::new(value),
        }
    }

    /// Run `body` on the state. The caller must be inside [`Spine::with_volume_lock`]: every other
    /// reach of the cell is under that lock too.
    ///
    /// # Safety
    ///
    /// The caller holds the spine's volume lock (is inside `Spine::with_volume_lock`).
    pub unsafe fn with<R>(&self, body: impl FnOnce(&mut T) -> R) -> R {
        // SAFETY: the caller holds the spine's volume lock, which serializes every reach of the
        // cell, so this is the only reference to the value for the body's life.
        body(unsafe { &mut *self.value.get() })
    }
}
