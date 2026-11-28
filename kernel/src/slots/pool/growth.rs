//! Growing a pool: a chunk made in place ([`Slots::grow`]), or made outside the owner's lock
//! ([`Chunk`]) and adopted.

use core::marker::PhantomData;
use core::ptr::NonNull;

use super::{Slot, Slots, State, NONE};
use crate::slots::reserve::Reserve;
use crate::slots::{pages_of, ChunkDir, Codec, Full, Paged, Pages, Record, Unpublished};
use crate::sync::field::field_ptr;

impl<T: Record, C: Codec, const PER: usize, D: ChunkDir> Slots<T, C, PER, D> {
    /// [`Slots::allocate`], making chunks as it needs them.
    pub fn allocate_or_grow(
        &mut self,
        lane: usize,
        pages: &impl Pages,
    ) -> Result<(C::Id, &mut T), Full> {
        loop {
            match self.take(lane, State::Live) {
                Err(Full::NoChunk) => self.grow(pages)?,
                Err(full) => return Err(full),
                Ok(index) => return Ok(self.taken(index)),
            }
        }
    }

    /// The chunk the next [`Slots::grow`] makes.
    pub fn next_chunk(&self) -> u32 {
        self.made
    }

    /// Whether every made slot lies past the codec's limit, so no chunk would help.
    fn at_limit(&self) -> bool {
        self.made as u64 * PER as u64 > Self::LIMIT as u64
    }

    /// Make the next chunk, every slot written fresh, and publish it with any directory page it
    /// needs. Only where taking pages is legal. On failure the pool is as it was.
    pub fn grow(&mut self, pages: &impl Pages) -> Result<(), Full> {
        if self.at_limit() {
            return Err(Full::Limit);
        }
        let chunk = Chunk::<T, PER, D>::make(self.made, pages).ok_or(Full::NoChunk)?;
        self.adopt(chunk).map_err(|refused| {
            let why = refused.why;
            refused.chunk.give_back(pages);
            why
        })
    }

    /// Whether the next allocation of `lane` needs a chunk made first.
    pub fn needs_chunk(&self, lane: usize) -> bool {
        self.free[lane].head == NONE
            && self.fresh[lane] <= Self::LIMIT
            && self.fresh[lane] / PER as u32 >= self.made
    }

    /// Publish a chunk made outside the owner's lock ([`Chunk::make`]) as the next one, with the
    /// directory pages it carries: takes and gives back no page, so it is legal inside a
    /// `LevelCell<High>`. A chunk not the next (another took its place, or the pool is at its
    /// limit) is handed back whole, the pool unchanged, for its maker to give back.
    pub fn adopt(&mut self, chunk: Chunk<T, PER, D>) -> Result<(), Refused<T, PER, D>> {
        let refused = if self.at_limit() {
            Some(Full::Limit)
        } else if chunk.number != self.made {
            Some(Full::NoChunk)
        } else {
            None
        };
        if let Some(why) = refused {
            return Err(Refused { why, chunk });
        }
        // A failed publication puts back the directory pages it took: the chunk goes back whole.
        // SAFETY: only `Chunk::make` makes a chunk: every slot written fresh, its pages the
        // pool's (`Slots::reset` gives them back to the same `pages`), named by nothing else.
        let published = unsafe {
            self.chunks
                .publish(chunk.number, chunk.at, &chunk.directory)
        };
        match published {
            Ok(()) => {
                // The chunk carried exactly the pages the publication took.
                assert_eq!(
                    chunk.directory.len(),
                    0,
                    "a chunk's directory pages, all used"
                );
                self.made += 1;
                Ok(())
            }
            Err(unpublished) => Err(Refused {
                why: match unpublished {
                    Unpublished::Capacity => Full::Limit,
                    Unpublished::Raced | Unpublished::NoPage => Full::NoChunk,
                },
                chunk,
            }),
        }
    }
}

/// A chunk of `PER` fresh slots with the directory pages its publication needs, made outside the
/// owner's lock (where taking pages is legal) for [`Slots::adopt`] to publish or hand back.
#[must_use = "a chunk not adopted holds its pages"]
pub struct Chunk<T: Record, const PER: usize, D: ChunkDir = Paged> {
    number: u32,
    at: NonNull<u8>,
    directory: Reserve,
    _records: PhantomData<(T, D)>,
}

impl<T: Record, const PER: usize, D: ChunkDir> Chunk<T, PER, D> {
    /// Chunk `number` ([`Slots::next_chunk`]), every slot written fresh, with the directory pages
    /// publishing it as the next chunk takes; none when `pages` has too few.
    pub fn make(number: u32, pages: &impl Pages) -> Option<Self> {
        let directory = Reserve::take_from(D::next_pages(number), pages)?;
        let Some(at) = pages.take(pages_of::<Slot<T>>(PER)) else {
            directory.give_back(pages);
            return None;
        };
        let first = number as usize * PER;
        let slots = at.cast::<Slot<T>>().as_ptr();
        for offset in 0..PER {
            let slot = slots.wrapping_add(offset);
            // SAFETY: the pages hold PER slots, page-aligned (so aligned for `Slot<T>`), and are
            // ours alone until published; each slot is written whole, field by field.
            unsafe { field_ptr!(slot, Slot<T>, uniq).write(1) };
            // SAFETY: as above.
            unsafe { field_ptr!(slot, Slot<T>, state).write(State::Fresh) };
            // SAFETY: as above.
            unsafe { field_ptr!(slot, Slot<T>, next).write(NONE) };
            // SAFETY: as above; the record's address, valid for writes.
            unsafe { T::write_fresh(field_ptr!(slot, Slot<T>, value), (first + offset) as u32) };
        }
        Some(Chunk {
            number,
            at,
            directory,
            _records: PhantomData,
        })
    }

    /// Give a chunk no pool adopted back to `pages`, the ones it was made from: its slots' pages
    /// and the directory pages it carries. Only where giving pages back is legal.
    pub fn give_back(self, pages: &impl Pages) {
        self.directory.give_back(pages);
        // SAFETY: made from `pages` by `make`, never published, referred to by nothing.
        unsafe { pages.give(self.at, pages_of::<Slot<T>>(PER)) };
    }
}

/// A chunk [`Slots::adopt`] did not publish, and why: its maker gives it back
/// ([`Chunk::give_back`]).
#[must_use = "a refused chunk holds its pages"]
pub struct Refused<T: Record, const PER: usize, D: ChunkDir = Paged> {
    pub why: Full,
    pub chunk: Chunk<T, PER, D>,
}

impl<T: Record, const PER: usize, D: ChunkDir> core::fmt::Debug for Refused<T, PER, D> {
    fn fmt(&self, out: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(out, "Refused({:?}, chunk {})", self.why, self.chunk.number)
    }
}

#[cfg(test)]
mod tests {
    use std::vec::Vec;

    use super::*;
    use crate::slots::testkit::*;
    use crate::slots::*;

    /// Allocation fails with NoChunk until a chunk is made, then fills it; Limit comes exactly at
    /// the codec's highest index. A grow that finds no pages leaves the pool as it was.
    #[test]
    fn fill_and_grow() {
        let pages = HostPages::new();
        let mut pool = boxed(Slots::<Rec, Small<9, false>, 4, Inline<8>>::new());
        assert_eq!(pool.allocate(0).err(), Some(Full::NoChunk));
        let mut ids = Vec::new();
        loop {
            match pool.allocate(0) {
                Ok((id, rec)) => {
                    assert_eq!(
                        rec.index, id.index as u32,
                        "written fresh for its own index"
                    );
                    rec.value = id.index as u32 * 10;
                    ids.push(id);
                }
                Err(Full::NoChunk) => pool.grow(&pages).unwrap(),
                Err(Full::Limit) => break,
            }
        }
        assert_eq!(ids.len(), 10, "indices 0 to 9");
        assert_eq!(pool.live(), 10);
        assert_eq!(pool.high_water(), 10);
        assert_eq!(
            pool.grow(&pages),
            Err(Full::Limit),
            "no chunk past the limit"
        );
        for id in &ids {
            assert_eq!(pool.get(*id).unwrap().value, id.index as u32 * 10);
        }

        let mut pool = boxed(Slots::<Rec, Small<99, false>, 4, Inline<32>>::new());
        let pages = HostPages::with_budget(1);
        pool.grow(&pages).unwrap();
        let ids: Vec<_> = (0..4).map(|_| pool.allocate(0).unwrap().0).collect();
        assert_eq!(pool.allocate(0).err(), Some(Full::NoChunk));
        assert_eq!(pool.grow(&pages), Err(Full::NoChunk), "no pages left");
        assert_eq!(pool.allocate_or_grow(0, &pages).err(), Some(Full::NoChunk));
        assert_eq!(
            (pool.live(), pool.high_water(), pool.next_chunk()),
            (4, 4, 1)
        );
        assert!(ids.iter().all(|id| pool.get(*id).is_some()));
        pages.set_budget(1);
        assert!(pool.allocate_or_grow(0, &pages).is_ok());
    }

    /// A record's address never changes as the pool grows.
    #[test]
    fn addresses_are_stable_across_growth() {
        let pages = HostPages::new();
        let mut pool = boxed(Kernel::<1, 2048>::new());
        let (first, _) = pool.allocate_or_grow(0, &pages).unwrap();
        let before = pool.address(0).unwrap();
        let mut addresses = Vec::new();
        for _ in 0..2000 {
            let (id, rec) = pool.allocate_or_grow(0, &pages).unwrap();
            addresses.push((id, rec as *mut Rec));
        }
        assert_eq!(pool.address(0), Some(before));
        assert_eq!(
            pool.get(first).map(|r| r as *const Rec),
            Some(before.as_ptr().cast_const())
        );
        for (id, at) in addresses {
            assert_eq!(pool.address(id.index as u32).unwrap().as_ptr(), at);
        }
        assert_eq!(pool.address(2001), None, "an unmade chunk's");
    }

    /// A chunk made outside the owner's lock and adopted in it; one not the next is handed back
    /// whole, holding its pages until its maker gives them back.
    #[test]
    fn two_phase_growth() {
        let pages = HostPages::new();
        let mut t = boxed(Kernel::<4, 8>::new());
        assert!(t.needs_chunk(0));
        let chunk = Chunk::make(t.next_chunk(), &pages).unwrap();
        let stale = Chunk::make(t.next_chunk(), &pages).unwrap();
        t.adopt(chunk).unwrap();
        assert!(!t.needs_chunk(0));
        assert_eq!(pages.held(), 2);
        let refused = t.adopt(stale).unwrap_err();
        assert_eq!(refused.why, Full::NoChunk);
        assert_eq!(pages.held(), 2, "adopting gives nothing back");
        refused.chunk.give_back(&pages);
        assert_eq!(pages.held(), 1, "the stale chunk given back");
        assert_eq!(t.allocate(0).unwrap().1.index, 0);
    }
}
