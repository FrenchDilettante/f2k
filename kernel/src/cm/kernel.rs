//! The kernel's registry: one [`Registry`], reached a step at a time at the high level, and grown
//! and shrunk between steps.

#[cfg(target_arch = "x86")]
use core::sync::atomic::{AtomicU32, Ordering as Atomic};

#[cfg(target_arch = "x86")]
use super::registry::Made;
use super::registry::{Need, Registry};
#[cfg(target_arch = "x86")]
use super::seed::{DESKTOP, PRIORITY_CONTROL, PRIORITY_SEPARATION, WAIT_TO_KILL_APP_TIMEOUT};
#[cfg(target_arch = "x86")]
use crate::level::{self, High, LevelCell};
use crate::status::*;

/// The kernel's registry: started at boot ([`init`]), then reached by the key services one short
/// step at a time ([`with_registry`]).
///
/// No interrupt or DPC reaches it: its callers are system services, which run with interrupts
/// masked. A step never waits, never touches its caller's memory (the services copy through pages
/// staged outside it) and never reaches other high-level state (the clock's reading included), so
/// it runs at the high level through the bridge: each step masks interrupts for its length, as its
/// callers have already, and a step reaching the registry from inside another's borrow is refused.
/// The pool is such other state: the storage and the records' pools grow, and the storage shrinks,
/// between steps ([`storing`], [`settle`]).
// Note: Windows 2000 guards the registry with a passive-level lock of its own (an ERESOURCE, taken
// for the length of a registry call). That is the faithful protection, to adopt together with the
// object directory's lock.
#[cfg(target_arch = "x86")]
static REGISTRY: LevelCell<High, Registry> = LevelCell::new(Registry::empty());

/// The pages the kernel's registry's storage holds, as [`settle`] last counted them.
#[cfg(target_arch = "x86")]
static HELD: AtomicU32 = AtomicU32::new(0);

/// Start the kernel's registry: its first chunks, and the keys and the values it has from its boot
/// on. Once, at boot.
///
/// # Panics
///
/// The nonpaged pool has no room for the first chunks.
#[cfg(target_arch = "x86")]
pub fn init() {
    let first = Made::first().expect("the nonpaged pool holds the registry's first chunks");
    with_registry(|registry| registry.start(first));
    settle();
    if let Some(wait) = crate::session::option_wait() {
        storing(|registry| registry.set_decimal(DESKTOP, WAIT_TO_KILL_APP_TIMEOUT, wait))
            .expect("the registry holds the seed");
    }
}

/// The current user's WaitToKillAppTimeout (`DESKTOP`'s), read at each session's end as Windows
/// 2000's console server reads it; none when it is missing or no decimal number.
#[cfg(target_arch = "x86")]
pub fn wait_to_kill_app_timeout() -> Option<u32> {
    with_registry(|registry| registry.decimal(DESKTOP, WAIT_TO_KILL_APP_TIMEOUT))
}

/// Run `step`, a change to the kernel's registry, as a step: when it finds something missing (no
/// room in the storage's chunks while the quota has room for another, or no record left in its
/// pool's chunks), that is made from the pool between steps and `step` runs again (a fresh chunk
/// holds what one store puts in chunks). Then [`settle`].
#[cfg(target_arch = "x86")]
pub fn storing<R>(step: impl FnMut(&mut Registry) -> Result<R, NtStatus>) -> Result<R, NtStatus> {
    let result = supplied(&mut Kernel, step);
    settle();
    result
}

/// A way to a registry, one step at a time: the kernel's through the bridge ([`Kernel`]), or a
/// test's own.
#[cfg(any(target_arch = "x86", test))]
pub(super) trait Reach {
    fn reach<R>(&mut self, step: impl FnOnce(&mut Registry) -> R) -> R;
}

/// The kernel's registry, through [`with_registry`].
#[cfg(target_arch = "x86")]
struct Kernel;

#[cfg(target_arch = "x86")]
impl Reach for Kernel {
    fn reach<R>(&mut self, step: impl FnOnce(&mut Registry) -> R) -> R {
        with_registry(step)
    }
}

/// How many times a step runs again for what it found missing: a step takes at most one record
/// and room in the storage, so it needs at most a chunk of records, then a chunk of the storage.
#[cfg(any(target_arch = "x86", test))]
const SUPPLIES: usize = 2;

/// `step` run on the registry `registry` reaches, and run again (at most [`SUPPLIES`] times) once
/// what it found missing is made outside it and handed in: [`storing`]'s work. What the registry
/// refuses (another step took the room meanwhile, or the quota has none) is given back outside it.
#[cfg(any(target_arch = "x86", test))]
pub(super) fn supplied<R>(
    registry: &mut impl Reach,
    mut step: impl FnMut(&mut Registry) -> Result<R, NtStatus>,
) -> Result<R, NtStatus> {
    let mut result = registry.reach(&mut step);
    for _ in 0..SUPPLIES {
        if result.is_ok() {
            break;
        }
        let Some(made) = registry.reach(Registry::need).and_then(Need::make) else {
            break;
        };
        if let Err(made) = registry.reach(|registry| registry.supply(made)) {
            made.give_back();
            break;
        }
        result = registry.reach(&mut step);
    }
    result
}

/// Give the pages the kernel's registry let go back to the pool, and count the pages its storage
/// holds ([`held_frames`]): after each step that may let pages go, outside the registry.
#[cfg(target_arch = "x86")]
pub fn settle() {
    while let Some(pages) = with_registry(Registry::take_released) {
        drop(pages);
    }
    HELD.store(
        with_registry(|registry| registry.pages()) as u32,
        Atomic::Relaxed,
    );
}

/// The frames the kernel's registry's storage holds: allocations that outlive the process that
/// made them, which the teardown audits count with the free frames.
#[cfg(target_arch = "x86")]
pub fn held_frames() -> u32 {
    HELD.load(Atomic::Relaxed)
}

/// Run `step` on the kernel's registry (see [`REGISTRY`]), through the bridge to the high level.
///
/// # Panics
///
/// The processor is already at the high level: `step`, or code it calls, reaching the registry
/// again from inside its own borrow, or the caller holding other high-level state.
#[cfg(target_arch = "x86")]
pub fn with_registry<R>(step: impl FnOnce(&mut Registry) -> R) -> R {
    level::raised::<High, _>(|high| step(&mut REGISTRY.get(high)))
}

/// The registry's Win32PrioritySeparation (`PriorityControl`'s), read at boot as Windows 2000's
/// kernel reads it (its control vector, into PsRawPrioritySeparation); the Professional default
/// when it is missing or no REG_DWORD.
#[cfg(target_arch = "x86")]
pub fn priority_separation() -> u32 {
    with_registry(|registry| registry.dword(PRIORITY_CONTROL, PRIORITY_SEPARATION))
        .unwrap_or(crate::process::foreground::DEFAULT_PRIORITY_SEPARATION)
}

/// Flush the hives to their files, the shutdown's step before the file systems are done, as
/// Windows 2000's kernel flushes them when it shuts down. Nothing to write yet: the hives live in
/// kernel memory alone, none of them on disk.
pub fn flush_hives() {}
