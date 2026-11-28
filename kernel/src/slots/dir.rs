//! Chunk directories: where a pool finds its chunks ([`ChunkDir`]), and the fixed one
//! ([`Inline`]).

use core::ptr::{null_mut, NonNull};
use core::sync::atomic::{AtomicPtr, Ordering};

use super::{Pages, Unpublished};

/// Where a pool finds its chunk `i`.
///
/// # Safety
///
/// [`ChunkDir::chunk`] answers only what [`ChunkDir::publish`] published (Acquire against its
/// Release), until [`ChunkDir::release`]; the directory's own pages come only from the `pages`
/// [`ChunkDir::publish`] is handed.
pub unsafe trait ChunkDir {
    /// How many chunks it can name.
    const CAPACITY: u32;

    /// Chunk `chunk`'s address, without a lock; none if unmade.
    fn chunk(&self, chunk: u32) -> Option<NonNull<u8>>;

    /// Publish chunk `chunk`, fully written, at `at` (Release), with a compare-and-swap against
    /// none, so racing publishers make one chunk. The directory pages it needs come from `pages`,
    /// one at a time, and those of a lost race go back to it.
    ///
    /// # Safety
    ///
    /// `at` is a chunk as the directory's users read it (its pages taken from the `pages` its
    /// [`ChunkDir::release`] will be handed, every record written), which nothing else refers to:
    /// once published, every pool resolving through the directory reads it.
    unsafe fn publish(
        &self,
        chunk: u32,
        at: NonNull<u8>,
        pages: &impl Pages,
    ) -> Result<(), Unpublished>;

    /// The directory pages publishing chunk `chunk` would take now.
    fn missing_pages(&self, chunk: u32) -> usize;

    /// The directory pages publishing chunk `chunk` takes when the chunks published are exactly
    /// `0..chunk`: a [`Slots`]' next chunk, known without the directory.
    fn next_pages(chunk: u32) -> usize;

    /// Give back every published chunk (each `chunk_pages` long) and the directory's own pages,
    /// leaving it empty.
    ///
    /// # Safety
    ///
    /// Nothing refers to the chunks any more, nothing resolves through the directory meanwhile,
    /// and every page was taken from `pages`.
    unsafe fn release(&self, chunk_pages: usize, pages: &impl Pages);
}

/// A directory that starts empty in place: one a pool can hold itself.
pub trait EmptyDir: ChunkDir {
    /// A directory naming no chunk, holding no page.
    #[allow(clippy::declare_interior_mutable_const)]
    const EMPTY: Self;
}

// SAFETY: every answer is the referenced directory's.
unsafe impl<D: ChunkDir> ChunkDir for &D {
    const CAPACITY: u32 = D::CAPACITY;

    fn chunk(&self, chunk: u32) -> Option<NonNull<u8>> {
        (**self).chunk(chunk)
    }

    unsafe fn publish(
        &self,
        chunk: u32,
        at: NonNull<u8>,
        pages: &impl Pages,
    ) -> Result<(), Unpublished> {
        // SAFETY: the caller's contract.
        unsafe { (**self).publish(chunk, at, pages) }
    }

    fn missing_pages(&self, chunk: u32) -> usize {
        (**self).missing_pages(chunk)
    }

    fn next_pages(chunk: u32) -> usize {
        D::next_pages(chunk)
    }

    unsafe fn release(&self, chunk_pages: usize, pages: &impl Pages) {
        // SAFETY: the caller's contract.
        unsafe { (**self).release(chunk_pages, pages) }
    }
}

/// A fixed directory of `N` chunk pointers: for a table whose Windows ceiling is small and fixed
/// (the GDI table), where `N × PER` is that ceiling. Its static footprint is `4 × N` bytes.
pub struct Inline<const N: usize>([AtomicPtr<u8>; N]);

// SAFETY: `chunk` loads with Acquire what `publish` stored with Release; `release` empties it.
unsafe impl<const N: usize> ChunkDir for Inline<N> {
    const CAPACITY: u32 = N as u32;

    #[inline(always)]
    fn chunk(&self, chunk: u32) -> Option<NonNull<u8>> {
        NonNull::new(self.0.get(chunk as usize)?.load(Ordering::Acquire))
    }

    unsafe fn publish(
        &self,
        chunk: u32,
        at: NonNull<u8>,
        _: &impl Pages,
    ) -> Result<(), Unpublished> {
        let entry = self.0.get(chunk as usize).ok_or(Unpublished::Capacity)?;
        entry
            .compare_exchange(null_mut(), at.as_ptr(), Ordering::AcqRel, Ordering::Acquire)
            .map(|_| ())
            .map_err(|_| Unpublished::Raced)
    }

    fn missing_pages(&self, _: u32) -> usize {
        0
    }

    fn next_pages(_: u32) -> usize {
        0
    }

    unsafe fn release(&self, chunk_pages: usize, pages: &impl Pages) {
        for entry in &self.0 {
            if let Some(at) = NonNull::new(entry.swap(null_mut(), Ordering::AcqRel)) {
                // SAFETY: the caller's contract: published from `pages`, referred to no more.
                unsafe { pages.give(at, chunk_pages) };
            }
        }
    }
}

impl<const N: usize> EmptyDir for Inline<N> {
    #[allow(clippy::declare_interior_mutable_const)]
    const EMPTY: Self = Inline([const { AtomicPtr::new(null_mut()) }; N]);
}

#[cfg(test)]
mod tests {
    use crate::slots::testkit::*;
    use crate::slots::*;

    /// A fixed directory of N chunks reaches Limit at N × PER slots.
    #[test]
    fn an_inline_directory_ends_at_its_chunks() {
        let pages = HostPages::new();
        let mut pool = boxed(Kernel::<4, 3>::new());
        for _ in 0..12 {
            pool.allocate_or_grow(0, &pages).unwrap();
        }
        assert_eq!(pool.allocate_or_grow(0, &pages).err(), Some(Full::Limit));
        assert_eq!(pool.grow(&pages), Err(Full::Limit));
        assert_eq!(pages.held(), 3);
    }
}
