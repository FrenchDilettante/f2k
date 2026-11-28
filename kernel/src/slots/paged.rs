//! The growable chunk directory ([`Paged`]): a tree of pages that deepens as chunks are added.

use core::ptr::{null_mut, NonNull};
use core::sync::atomic::{AtomicPtr, Ordering};

use super::{ChunkDir, EmptyDir, Pages, Unpublished, PAGE};

/// The entries of a full directory page: 1,024 on the target, 512 on a 64-bit host.
pub const FANOUT: usize = PAGE / core::mem::size_of::<*mut u8>();

/// The growable directory: a tree of pages of `F` entries ([`FANOUT`], fewer only in tests).
///
/// The root is chunk 0 itself at height 0 (so a one-chunk pool holds no directory page), a page
/// of chunk pointers at height 1, and above that a page of pointers to pages one lower. A chunk
/// past the tree's span deepens it: a new root takes the old one as its entry 0. It names every
/// u32 chunk (at height 4 for 1,024 entries), so it never sets a pool's limit, and its static
/// footprint is one pointer.
///
/// New pages are written while only their maker sees them, then join the tree with one
/// compare-and-swap (Release) at the topmost, so the tree is published bottom up: a reader's
/// Acquire loads, level by level, find whole pages and whole chunks. Under the owner's lock the
/// swap never fails; between [`SideTable::ensure`]'s racers the loser gives its pages back.
pub struct Paged<const F: usize = FANOUT> {
    /// The root's address with its height in the low bits (a page's address has 12 clear); null
    /// when empty.
    root: AtomicPtr<u8>,
}

/// The low bits of [`Paged`]'s root word that hold the height.
const HEIGHT_BITS: usize = PAGE - 1;

impl<const F: usize> Paged<F> {
    /// The entries per page as a u64. At least 4, so the height stays within 16 and a
    /// publication within [`RESERVE`] pages; a power of two, so a resolution shifts and masks
    /// (a u64 division is a library call on x86, on the path of every thread record's look-up).
    const FAN: u64 = {
        assert!(F >= 4 && F * core::mem::size_of::<*mut u8>() <= PAGE);
        assert!(F.is_power_of_two());
        F as u64
    };
    /// The bits of a chunk number one level of the tree takes.
    const SHIFT: u32 = Self::FAN.trailing_zeros();

    /// The chunks a tree of `height` spans.
    const fn span(height: u32) -> u64 {
        1 << (Self::SHIFT * height)
    }

    /// Whether a tree of `height` spans chunk `chunk`.
    #[inline(always)]
    const fn spans(chunk: u32, height: u32) -> bool {
        let bits = Self::SHIFT * height;
        bits >= u32::BITS || chunk >> bits == 0
    }

    /// The lowest height whose tree spans chunk `chunk`.
    const fn height(chunk: u32) -> u32 {
        let mut height = 0;
        while !Self::spans(chunk, height) {
            height += 1;
        }
        height
    }

    /// Chunk `chunk`'s entry in its page at `level` (1: the page of chunk pointers).
    #[inline(always)]
    const fn digit(chunk: u32, level: u32) -> usize {
        ((chunk >> (Self::SHIFT * (level - 1))) as usize) & (F - 1)
    }

    /// Entry `index` of directory page `page`.
    ///
    /// # Safety
    ///
    /// `page` is a directory page, taken and not given back while the reference lives.
    unsafe fn entry<'a>(page: *mut u8, index: usize) -> &'a AtomicPtr<u8> {
        debug_assert!(index < F);
        // SAFETY: the caller's contract; a page holds F pointers, zeroed (null) when taken.
        unsafe { &*page.cast::<AtomicPtr<u8>>().wrapping_add(index) }
    }

    fn split(root: *mut u8) -> (*mut u8, u32) {
        let height = root.addr() & HEIGHT_BITS;
        (root.wrapping_sub(height), height as u32)
    }

    fn join(top: *mut u8, height: u32) -> *mut u8 {
        top.wrapping_add(height as usize)
    }

    /// The pages that carry chunk `chunk` at `at` down from a page at `height`, made from
    /// `pages` and unpublished: the top's address (`at` itself at height 0).
    fn build(
        chunk: u32,
        height: u32,
        at: NonNull<u8>,
        pages: &impl Pages,
    ) -> Result<*mut u8, Unpublished> {
        let mut below = at.as_ptr();
        for level in 1..=height {
            let Some(page) = pages.take(1) else {
                // SAFETY: built just now from `pages`, never published.
                unsafe { Self::unbuild(chunk, level - 1, below, pages) };
                return Err(Unpublished::NoPage);
            };
            // SAFETY: a page just taken, ours alone.
            unsafe { Self::entry(page.as_ptr(), Self::digit(chunk, level)) }
                .store(below, Ordering::Relaxed);
            below = page.as_ptr();
        }
        Ok(below)
    }

    /// Give back the pages of an unpublished [`Paged::build`], each emptied; the chunk stays.
    ///
    /// # Safety
    ///
    /// `top` is that build's, for `chunk` and `height`, never published.
    unsafe fn unbuild(chunk: u32, height: u32, top: *mut u8, pages: &impl Pages) {
        let mut page = top;
        for level in (1..=height).rev() {
            // SAFETY: a page of the build, ours alone.
            let below = unsafe { Self::entry(page, Self::digit(chunk, level)) }
                .swap(null_mut(), Ordering::Relaxed);
            // SAFETY: a page of the build: not null.
            let taken = unsafe { NonNull::new_unchecked(page) };
            // SAFETY: taken from `pages` by the build, referred to by nothing now.
            unsafe { pages.give(taken, 1) };
            page = below;
        }
    }

    /// Give back the tree at `at` of `height`: its chunks and its pages.
    ///
    /// # Safety
    ///
    /// As [`ChunkDir::release`]'s; the tree is unpublished.
    unsafe fn give_tree(at: *mut u8, height: u32, chunk_pages: usize, pages: &impl Pages) {
        if height > 0 {
            for index in 0..F {
                // SAFETY: a page of the tree, ours alone now.
                let below = unsafe { Self::entry(at, index) }.load(Ordering::Relaxed);
                if !below.is_null() {
                    // SAFETY: the caller's contract, one level down.
                    unsafe { Self::give_tree(below, height - 1, chunk_pages, pages) };
                }
            }
        }
        let length = if height == 0 { chunk_pages } else { 1 };
        // SAFETY: a page or chunk of the tree: not null.
        let taken = unsafe { NonNull::new_unchecked(at) };
        // SAFETY: the caller's contract: taken from `pages`, referred to no more.
        unsafe { pages.give(taken, length) };
    }
}

// SAFETY: every page and chunk joins the tree by a Release compare-and-swap after it is written,
// and every resolution loads each level with Acquire; pages are given back only by `release`
// (published ones) or by their maker before publication.
unsafe impl<const F: usize> ChunkDir for Paged<F> {
    /// Every u32 chunk but the last, whose number is the capacity check's bound.
    const CAPACITY: u32 = u32::MAX;

    fn chunk(&self, chunk: u32) -> Option<NonNull<u8>> {
        let (mut at, height) = Self::split(self.root.load(Ordering::Acquire));
        if at.is_null() || !Self::spans(chunk, height) {
            return None;
        }
        for level in (1..=height).rev() {
            // SAFETY: a published page, never given back before `release`.
            at = unsafe { Self::entry(at, Self::digit(chunk, level)) }.load(Ordering::Acquire);
            if at.is_null() {
                return None;
            }
        }
        NonNull::new(at)
    }

    unsafe fn publish(
        &self,
        chunk: u32,
        at: NonNull<u8>,
        pages: &impl Pages,
    ) -> Result<(), Unpublished> {
        if chunk == Self::CAPACITY {
            return Err(Unpublished::Capacity);
        }
        let wanted = Self::height(chunk);
        loop {
            let root = self.root.load(Ordering::Acquire);
            let (top, height) = Self::split(root);
            if top.is_null() {
                let made = Self::build(chunk, wanted, at, pages)?;
                let joined = Self::join(made, wanted);
                let swapped =
                    self.root
                        .compare_exchange(root, joined, Ordering::AcqRel, Ordering::Acquire);
                if swapped.is_ok() {
                    return Ok(());
                }
                // SAFETY: the build lost the race, so it is unpublished.
                unsafe { Self::unbuild(chunk, wanted, made, pages) };
                continue;
            }
            if height < wanted {
                // One level deeper: a new root whose entry 0 is the old one.
                let page = pages.take(1).ok_or(Unpublished::NoPage)?;
                // SAFETY: a page just taken, ours alone.
                let first = unsafe { Self::entry(page.as_ptr(), 0) };
                first.store(top, Ordering::Relaxed);
                let deeper = Self::join(page.as_ptr(), height + 1);
                let swapped =
                    self.root
                        .compare_exchange(root, deeper, Ordering::AcqRel, Ordering::Acquire);
                if swapped.is_err() {
                    first.store(null_mut(), Ordering::Relaxed);
                    // SAFETY: taken above, never published.
                    unsafe { pages.give(page, 1) };
                }
                continue;
            }
            if height == 0 {
                // The root is chunk 0, the one asked for.
                return Err(Unpublished::Raced);
            }
            let (mut page, mut level) = (top, height);
            loop {
                // SAFETY: a published page, never given back before `release`.
                let entry = unsafe { Self::entry(page, Self::digit(chunk, level)) };
                let below = entry.load(Ordering::Acquire);
                if !below.is_null() {
                    if level == 1 {
                        return Err(Unpublished::Raced);
                    }
                    (page, level) = (below, level - 1);
                    continue;
                }
                let made = Self::build(chunk, level - 1, at, pages)?;
                let swapped =
                    entry.compare_exchange(null_mut(), made, Ordering::AcqRel, Ordering::Acquire);
                if swapped.is_ok() {
                    return Ok(());
                }
                // SAFETY: the build lost the race, so it is unpublished; the entry is read again.
                unsafe { Self::unbuild(chunk, level - 1, made, pages) };
            }
        }
    }

    fn missing_pages(&self, chunk: u32) -> usize {
        let wanted = Self::height(chunk);
        let (top, height) = Self::split(self.root.load(Ordering::Acquire));
        if top.is_null() {
            return wanted as usize;
        }
        if height < wanted {
            // The new roots, and the chunk's own page at every level it lies past the old tree.
            let own = (1..wanted).filter(|&level| chunk as u64 >= Self::span(level));
            return (wanted - height) as usize + own.count();
        }
        let (mut page, mut level) = (top, height);
        while level > 1 {
            // SAFETY: a published page, never given back before `release`.
            let below = unsafe { Self::entry(page, Self::digit(chunk, level)) };
            let below = below.load(Ordering::Acquire);
            if below.is_null() {
                return level as usize - 1;
            }
            (page, level) = (below, level - 1);
        }
        0
    }

    fn next_pages(chunk: u32) -> usize {
        if chunk == 0 {
            return 0;
        }
        let (wanted, had) = (Self::height(chunk), Self::height(chunk - 1));
        // A new root when the tree deepens; a new page at every level the chunk starts.
        let starts = (1..wanted).filter(|&level| (chunk as u64).is_multiple_of(Self::span(level)));
        (wanted - had) as usize + starts.count()
    }

    unsafe fn release(&self, chunk_pages: usize, pages: &impl Pages) {
        let (top, height) = Self::split(self.root.swap(null_mut(), Ordering::AcqRel));
        if !top.is_null() {
            // SAFETY: the caller's contract; the tree is unpublished now.
            unsafe { Self::give_tree(top, height, chunk_pages, pages) };
        }
    }
}

impl<const F: usize> EmptyDir for Paged<F> {
    #[allow(clippy::declare_interior_mutable_const)]
    const EMPTY: Self = {
        let _ = Self::FAN;
        Paged {
            root: AtomicPtr::new(null_mut()),
        }
    };
}

#[cfg(test)]
mod tests {
    use core::ptr::addr_of_mut;
    use std::boxed::Box;
    use std::vec::Vec;

    use super::*;
    use crate::slots::side_table::Entry;
    use crate::slots::testkit::*;
    use crate::slots::*;

    /// A directory of 4 entries a page, so a few hundred chunks reach height 5.
    type Four = Paged<4>;

    /// The directory pages a tree holding `chunks` has: at each level up to the highest chunk's
    /// height, one per distinct chunk / F^level.
    fn tree_pages<const F: usize>(chunks: &[u32]) -> usize {
        let Some(&high) = chunks.iter().max() else {
            return 0;
        };
        (1..=Paged::<F>::height(high))
            .map(|level| {
                let mut pages: Vec<u64> = chunks
                    .iter()
                    .map(|&chunk| chunk as u64 / Paged::<F>::span(level))
                    .collect();
                pages.sort_unstable();
                pages.dedup();
                pages.len()
            })
            .sum()
    }

    fn height<const F: usize>(dir: &Paged<F>) -> u32 {
        Paged::<F>::split(dir.root.load(Ordering::SeqCst)).1
    }

    /// The root is null until the first chunk, which is the root itself; each later chunk takes
    /// the directory pages `next_pages` says, the tree deepening at 1, 4, 16, 64 and 256 chunks;
    /// every record keeps its address; reset gives every page back.
    #[test]
    fn a_paged_pool_deepens_as_it_grows() {
        let pages = HostPages::new();
        let mut pool = boxed(Slots::<Rec, Small<0xFFFE, false>, 1, Four>::new());
        assert!(pool.chunks.root.load(Ordering::SeqCst).is_null());
        assert_eq!(pool.address(0), None);
        let mut records = Vec::new();
        for chunk in 0..300u32 {
            let need = Four::next_pages(chunk);
            assert_eq!(need, pool.chunks.missing_pages(chunk), "chunk {chunk}");
            let held = pages.held();
            let (id, rec) = pool.allocate_or_grow(0, &pages).unwrap();
            assert_eq!(id.index as u32, chunk);
            rec.value = chunk + 7;
            records.push(rec as *mut Rec);
            assert_eq!(pages.held(), held + 1 + need, "chunk {chunk}");
            if chunk == 0 {
                assert_eq!((height(&pool.chunks), pages.held()), (0, 1), "no page");
            }
        }
        let all: Vec<u32> = (0..300).collect();
        assert_eq!(pages.held(), 300 + tree_pages::<4>(&all));
        assert_eq!(height(&pool.chunks), 5);
        for (index, at) in records.into_iter().enumerate() {
            let index = index as u32;
            assert_eq!(pool.address(index).unwrap().as_ptr(), at);
            assert_eq!(pool.get(Id::new(index as u16, 1)).unwrap().value, index + 7);
        }
        assert_eq!(pool.address(300), None);
        assert_eq!(pool.address(5000), None, "past the tree's span");
        // SAFETY: the chunks are `pages`', and nothing refers to them.
        unsafe { pool.reset(&pages) };
        assert_eq!(pages.held(), 0);
        assert!(pool.chunks.root.load(Ordering::SeqCst).is_null());
        assert_eq!(pool.allocate(0).err(), Some(Full::NoChunk));
    }

    /// At full fan-out: past a page of chunk pointers (a second leaf) and past 65,535 indices, an
    /// NT handle table's records all resolve.
    #[test]
    #[cfg_attr(miri, ignore)]
    fn a_paged_pool_passes_a_leaf_and_the_u16_indices() {
        let pages = HostPages::new();
        let mut t = boxed(Slots::<Rec, NtHandle, 64>::new());
        let mut handles = Vec::new();
        while handles.len() < 70_000 {
            let (h, rec) = t.allocate_or_grow(0, &pages).unwrap();
            rec.value = h;
            handles.push(h);
        }
        let chunks = t.next_chunk();
        assert!(chunks as usize > FANOUT);
        assert_eq!(height(&t.chunks), 2);
        let all: Vec<u32> = (0..chunks).collect();
        assert_eq!(pages.held(), chunks as usize + tree_pages::<FANOUT>(&all));
        assert!(handles.iter().all(|&h| t.get(h).unwrap().value == h));
        assert_eq!(t.get(70_001 << 2).map(|r| r.index), None);
    }

    /// A grow whose chunk finds pages but a directory page does not leaves the pool as it was,
    /// whether it lacked a page of the chunk's path or a new root.
    #[test]
    fn a_failed_directory_page_leaves_the_pool_unchanged() {
        let pages = HostPages::with_budget(1);
        let mut pool = boxed(Slots::<Rec, Small<0xFFFE, false>, 1, Four>::new());
        pool.grow(&pages).unwrap();
        let first = pool.address(0);
        pages.set_budget(1);
        assert_eq!(
            pool.grow(&pages),
            Err(Full::NoChunk),
            "chunk 1 needs a leaf"
        );
        assert_eq!(
            (pages.held(), pool.next_chunk(), height(&pool.chunks)),
            (1, 1, 0)
        );
        assert_eq!(pool.address(0), first);
        pages.set_budget(2);
        pool.grow(&pages).unwrap();
        pages.set_budget(2);
        pool.grow(&pages).unwrap();
        pool.grow(&pages).unwrap();
        assert_eq!(
            (pages.held(), pool.next_chunk(), height(&pool.chunks)),
            (5, 4, 1)
        );
        pages.set_budget(2);
        assert_eq!(
            pool.grow(&pages),
            Err(Full::NoChunk),
            "chunk 4: root, leaf, chunk"
        );
        assert_eq!(
            (pages.held(), pool.next_chunk(), height(&pool.chunks)),
            (5, 4, 1)
        );
        assert_eq!(pages.held(), 5);
        assert!(Chunk::<Rec, 1, Four>::make(4, &pages).is_none());
        assert_eq!(pages.held(), 5, "a chunk that cannot be made holds nothing");
        pages.set_budget(3);
        pool.grow(&pages).unwrap();
        assert_eq!((pages.held(), height(&pool.chunks)), (8, 2));
        assert!((0..5).all(|index| pool.address(index).is_some()));
    }

    /// A chunk made outside the owner's lock carries its directory pages, so adopting takes none;
    /// a stale one gives back its chunk and its pages.
    #[test]
    fn two_phase_growth_carries_the_directory() {
        let pages = HostPages::new();
        let mut t = boxed(Slots::<Rec, Small<0xFFFE, false>, 1, Four>::new());
        for _ in 0..4 {
            let chunk = Chunk::make(t.next_chunk(), &pages).unwrap();
            t.adopt(chunk).unwrap();
        }
        let chunk = Chunk::make(t.next_chunk(), &pages).unwrap();
        let stale = Chunk::make(t.next_chunk(), &pages).unwrap();
        let held = pages.held();
        pages.set_budget(0);
        t.adopt(chunk).unwrap();
        assert_eq!(pages.held(), held, "adopting took no page");
        assert_eq!(height(&t.chunks), 2);
        let refused = t.adopt(stale).unwrap_err();
        assert_eq!((refused.why, pages.held()), (Full::NoChunk, held));
        refused.chunk.give_back(&pages);
        assert_eq!(
            pages.held(),
            held - 3,
            "the stale chunk, its root and its leaf given back"
        );
        assert_eq!(
            t.address(4).map(|at| unsafe { (*at.as_ptr()).index }),
            Some(4)
        );
    }

    /// `ensure` in any order builds the same tree: a far index first makes a deep path at once,
    /// lower ones fill in beside it; an address leads back to its index; a foreign or shifted one
    /// to none.
    #[test]
    fn a_paged_side_table_fills_sparsely() {
        let pages = HostPages::new();
        let mut t = boxed(SideTable::<Rec, 2, Four>::new());
        assert_eq!(t.chunks.missing_pages(500), 5);
        t.ensure(1000, &pages).unwrap();
        assert_eq!((pages.held(), height(&t.chunks)), (6, 5));
        assert_eq!(
            (t.get(1000).unwrap().index, t.get(1001).unwrap().index),
            (1000, 1001)
        );
        assert!(t.get(999).is_none() && t.get(0).is_none());
        assert_eq!(t.chunks.missing_pages(0), 4);
        t.ensure(0, &pages).unwrap();
        assert_eq!(t.chunks.missing_pages(1), 0);
        t.ensure(3, &pages).unwrap();
        t.ensure(2, &pages).unwrap();
        assert_eq!(pages.held(), 3 + tree_pages::<4>(&[500, 0, 1]));
        t.get_mut(3).unwrap().value = 9;
        assert_eq!(t.get(3).unwrap().value, 9);
        for index in [0, 1, 2, 3, 1000, 1001] {
            let at = t.address(index).unwrap().as_ptr();
            // SAFETY: an address the table handed out.
            assert_eq!(unsafe { t.index_at(at) }, Some(index));
            assert_eq!(
                // SAFETY: as above.
                unsafe { SideTable::<Rec, 2, Four>::index_at_in(&t.chunks, at) },
                Some(index)
            );
            let shifted = at.cast::<u8>().wrapping_add(1).cast::<Rec>();
            // SAFETY: inside the table's chunk, so readable.
            assert_eq!(unsafe { t.index_at(shifted) }, None);
        }
        for index in [3, 7] {
            let foreign = Box::into_raw(Box::new(Entry {
                index,
                value: Rec { index, value: 0 },
            }));
            // SAFETY: derived from the whole entry, so its index is readable through it.
            let at = unsafe { addr_of_mut!((*foreign).value) };
            // SAFETY: as above.
            assert_eq!(unsafe { t.index_at(at) }, None, "not the table's");
            // SAFETY: made by `Box::into_raw` above.
            drop(unsafe { Box::from_raw(foreign) });
        }
        assert_eq!(
            SideTable::<Rec, 1, Four>::new().ensure(u32::MAX, &pages),
            Err(Exhausted::Limit)
        );
        let held = pages.held();
        pages.set_budget(1);
        assert_eq!(
            t.ensure(20, &pages),
            Err(Exhausted::NoPages),
            "a leaf and a chunk"
        );
        assert_eq!((pages.held(), t.chunks.missing_pages(10)), (held, 1));
    }

    /// Threads ensuring scattered indices at once, a far one deepening the tree under the others,
    /// make one chunk each and one page of each directory page; the losers give theirs back.
    #[test]
    fn paged_ensure_races_make_one_tree() {
        let rounds = if cfg!(miri) { 2 } else { 50 };
        for round in 0..rounds {
            let pages = HostPages::new();
            let t = SideTable::<Rec, 1, Four>::new();
            let sets: [&[u32]; 4] = [&[0, 300, 5], &[301, 1, 4000], &[4000, 6, 0], &[2, 302, 70]];
            std::thread::scope(|scope| {
                for thread in 0..8 {
                    let (t, pages) = (&t, &pages);
                    let set = sets[(thread + round) % 4];
                    scope.spawn(move || {
                        for &index in set {
                            t.ensure(index, pages).unwrap();
                        }
                    });
                }
            });
            let mut all: Vec<u32> = sets.concat();
            all.sort_unstable();
            all.dedup();
            assert_eq!(pages.held(), all.len() + tree_pages::<4>(&all));
            assert!(all
                .iter()
                .all(|&index| t.get(index).unwrap().index == index));
            // SAFETY: the table's pages are `pages`', and nothing refers to them.
            unsafe {
                t.chunks
                    .release(SideTable::<Rec, 1, Four>::CHUNK_PAGES, &pages)
            };
            assert_eq!(pages.held(), 0);
        }
    }

    /// Readers resolve through a directory kept apart from the pool, without borrowing it, while
    /// its owner grows it: every chunk they find is whole, and stays.
    #[test]
    fn readers_resolve_while_the_owner_grows() {
        const CHUNKS: u32 = if cfg!(miri) { 40 } else { 600 };
        type Pool<'d> = Slots<Rec, Small<0xFFFE, false>, 2, &'d Four>;
        let pages = HostPages::new();
        let dir = Four::EMPTY;
        let mut pool = Pool::on(&dir);
        let done = std::sync::atomic::AtomicBool::new(false);
        std::thread::scope(|scope| {
            for _ in 0..3 {
                let (dir, done) = (&dir, &done);
                scope.spawn(move || {
                    let mut seen = 0;
                    loop {
                        let finished = done.load(Ordering::Acquire);
                        let mut index = 0;
                        while let Some(at) = Pool::address_in(dir, index) {
                            // SAFETY: a published record, written before its publication and
                            // not changed since.
                            assert_eq!(unsafe { (*at.as_ptr()).index }, index);
                            index += 1;
                        }
                        assert!(index >= seen, "a published chunk stays");
                        seen = index;
                        if finished {
                            break;
                        }
                    }
                    assert_eq!(seen, CHUNKS * 2);
                });
            }
            for _ in 0..CHUNKS {
                pool.grow(&pages).unwrap();
            }
            done.store(true, Ordering::Release);
        });
        assert_eq!(
            pool.address(CHUNKS * 2 - 1),
            Pool::address_in(&dir, CHUNKS * 2 - 1)
        );
        // SAFETY: the chunks are `pages`', and the readers are gone.
        unsafe { pool.reset(&pages) };
        assert_eq!(pages.held(), 0);
    }
}
