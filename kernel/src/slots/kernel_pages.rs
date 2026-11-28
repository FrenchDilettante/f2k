//! Where the kernel's pools take their pages: the nonpaged pool on target, the host allocator in
//! the host builds.

use core::ptr::NonNull;
use core::sync::atomic::Ordering;

use super::{Pages, PAGE};

/// Chunks from the nonpaged pool, kept until given back, their frames counted
/// ([`chunk_frames`]).
#[cfg(target_arch = "x86")]
pub struct NonpagedPages;

/// The frames the pools' chunks and directory pages hold now.
#[cfg(target_arch = "x86")]
static CHUNK_FRAMES: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

/// The frames the pools' chunks and directory pages hold: at quiescence only the pools that keep
/// their peak hold any, so the teardown audits count them with the free frames.
#[cfg(target_arch = "x86")]
pub fn chunk_frames() -> u32 {
    CHUNK_FRAMES.load(Ordering::Relaxed)
}

#[cfg(target_arch = "x86")]
impl Pages for NonpagedPages {
    fn take(&self, pages: usize) -> Option<NonNull<u8>> {
        let block = crate::mem::pool::allocate(pages * PAGE)?;
        let at = block.virtual_address() as usize as *mut u8;
        // Kept until `give`, which rebuilds the block from its address.
        core::mem::forget(block);
        CHUNK_FRAMES.fetch_add(pages as u32, Ordering::Relaxed);
        NonNull::new(at)
    }

    unsafe fn give(&self, at: NonNull<u8>, pages: usize) {
        crate::mem::pool::release_block(at.as_ptr() as usize as u32, pages * PAGE);
        CHUNK_FRAMES.fetch_sub(pages as u32, Ordering::Relaxed);
    }
}

/// Pages from the host allocator, counted, with a budget a test lowers to make `take` fail: the
/// host builds' [`KERNEL_PAGES`] and the pools' own tests'.
#[cfg(not(target_arch = "x86"))]
pub struct HostPages {
    /// How many more pages `take` hands out.
    budget: core::sync::atomic::AtomicUsize,
    /// The pages taken and not given back.
    held: core::sync::atomic::AtomicUsize,
}

#[cfg(not(target_arch = "x86"))]
impl HostPages {
    pub const fn new() -> Self {
        Self::with_budget(usize::MAX)
    }

    pub const fn with_budget(pages: usize) -> Self {
        HostPages {
            budget: core::sync::atomic::AtomicUsize::new(pages),
            held: core::sync::atomic::AtomicUsize::new(0),
        }
    }

    pub fn set_budget(&self, pages: usize) {
        self.budget.store(pages, Ordering::SeqCst);
    }

    pub fn held(&self) -> usize {
        self.held.load(Ordering::SeqCst)
    }

    fn layout(pages: usize) -> std::alloc::Layout {
        std::alloc::Layout::from_size_align(pages * PAGE, PAGE).unwrap()
    }
}

#[cfg(not(target_arch = "x86"))]
impl Default for HostPages {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(not(target_arch = "x86"))]
impl Pages for HostPages {
    fn take(&self, pages: usize) -> Option<NonNull<u8>> {
        let mut left = self.budget.load(Ordering::SeqCst);
        loop {
            let after = left.checked_sub(pages)?;
            match self
                .budget
                .compare_exchange(left, after, Ordering::SeqCst, Ordering::SeqCst)
            {
                Ok(_) => break,
                Err(now) => left = now,
            }
        }
        // SAFETY: a nonzero size (every chunk holds a slot).
        let at = NonNull::new(unsafe { std::alloc::alloc_zeroed(Self::layout(pages)) })?;
        self.held.fetch_add(pages, Ordering::SeqCst);
        Some(at)
    }

    unsafe fn give(&self, at: NonNull<u8>, pages: usize) {
        // SAFETY: the caller's contract: one `take`'s pages, with its layout.
        unsafe { std::alloc::dealloc(at.as_ptr(), Self::layout(pages)) };
        self.held.fetch_sub(pages, Ordering::SeqCst);
    }
}

/// The pages the kernel's own pools grow from: the nonpaged pool on target.
#[cfg(target_arch = "x86")]
pub static KERNEL_PAGES: NonpagedPages = NonpagedPages;

/// The pages the kernel's own pools grow from: the host allocator in the host builds.
#[cfg(not(target_arch = "x86"))]
pub static KERNEL_PAGES: HostPages = HostPages::new();
