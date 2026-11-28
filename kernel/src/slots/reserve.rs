//! Directory pages taken ahead of a publication ([`Reserve`]).

use core::cell::Cell;
use core::ptr::{null_mut, NonNull};

use super::{Pages, PAGE};

/// The most directory pages one publication takes: at most 16 heights at 4 entries a page, a new
/// root for each and the chunk's own page below each.
const RESERVE: usize = 32;

/// Directory pages taken ahead and handed out one at a time, so a publication takes none where
/// that is not legal (inside a `LevelCell<High>`) and fails for want of pages before it changes
/// anything. Linked through their first word (zeroed as each is handed out): two words however
/// many it holds, so a [`Chunk`] carrying one goes back by value.
pub(super) struct Reserve {
    head: Cell<*mut u8>,
    count: Cell<usize>,
}

impl Reserve {
    const fn new() -> Self {
        Reserve {
            head: Cell::new(null_mut()),
            count: Cell::new(0),
        }
    }

    /// `count` pages from `pages`; none when it has too few, any taken given back.
    pub(super) fn take_from(count: usize, pages: &impl Pages) -> Option<Self> {
        let reserve = Self::new();
        for _ in 0..count {
            let Some(page) = pages.take(1) else {
                reserve.give_back(pages);
                return None;
            };
            // SAFETY: a page just taken from `pages`, zeroed, ours alone.
            unsafe { reserve.push(page.as_ptr()) };
        }
        Some(reserve)
    }

    /// Add `page`, a zeroed page of ours, linking it ahead of the others.
    ///
    /// # Safety
    ///
    /// `page` is a whole page, page-aligned, which nothing else refers to until it is handed out.
    unsafe fn push(&self, page: *mut u8) {
        let count = self.count.get();
        assert!(count < RESERVE, "a reserve within its capacity");
        // SAFETY: the caller's contract: ours alone, aligned for a pointer.
        unsafe { page.cast::<*mut u8>().write(self.head.get()) };
        self.head.set(page);
        self.count.set(count + 1);
    }

    /// The pages it holds.
    pub(super) fn len(&self) -> usize {
        self.count.get()
    }

    /// Give every page left back to `pages`, where they came from.
    pub(super) fn give_back(&self, pages: &impl Pages) {
        while let Some(page) = self.take(1) {
            // SAFETY: taken from `pages` by `take_from`, referred to by nothing.
            unsafe { pages.give(page, 1) };
        }
    }
}

impl Pages for Reserve {
    fn take(&self, pages: usize) -> Option<NonNull<u8>> {
        let count = self.count.get();
        if pages != 1 || count == 0 {
            return None;
        }
        let page = self.head.get();
        // SAFETY: the head of the reserve's list, a page of ours whose first word links the next;
        // zeroed again, as `take` hands pages out.
        let next = unsafe { page.cast::<*mut u8>().replace(null_mut()) };
        self.head.set(next);
        self.count.set(count - 1);
        NonNull::new(page)
    }

    unsafe fn give(&self, at: NonNull<u8>, pages: usize) {
        assert_eq!(pages, 1, "a directory page");
        // SAFETY: the caller's contract: a page of ours, referred to no more. Zeroed, as `take`
        // hands pages out.
        unsafe { at.as_ptr().write_bytes(0, PAGE) };
        // SAFETY: as above: the caller's page, now zeroed.
        unsafe { self.push(at.as_ptr()) };
    }
}
