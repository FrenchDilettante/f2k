//! Reserved slots, filled later, and slots placed at chosen indices (an inherited handle table).

use super::{Slots, State};
use crate::slots::{ChunkDir, Codec, Full, Pages, Record};

impl<T: Record, C: Codec, const PER: usize, D: ChunkDir> Slots<T, C, PER, D> {
    /// Reserve a slot of `lane`: its id, which names nothing until [`Slots::fill`].
    pub fn reserve(&mut self, lane: usize) -> Result<C::Id, Full> {
        let index = self.take(lane, State::Reserved)?;
        Ok(C::encode(index, self.meta(index).0))
    }

    /// [`Slots::reserve`], making chunks as it needs them.
    pub fn reserve_or_grow(&mut self, lane: usize, pages: &impl Pages) -> Result<C::Id, Full> {
        loop {
            match self.reserve(lane) {
                Err(Full::NoChunk) => self.grow(pages)?,
                other => return other,
            }
        }
    }

    /// Make the reserved slot `id` live: its record, for the owner to renew.
    pub fn fill(&mut self, id: C::Id) -> Option<&mut T> {
        let index = self.find(id, State::Reserved)?;
        self.live += 1;
        self.set_state(index, State::Live);
        Some(self.value(index))
    }

    /// Give back the reserved slot `id`, its count moved on; false when `id` names none.
    pub fn unreserve(&mut self, id: C::Id) -> bool {
        let Some(index) = self.find(id, State::Reserved) else {
            return false;
        };
        self.release(index);
        true
    }

    /// Make slot `index` live, on a pool nothing was allocated from yet, making chunks as it
    /// needs them: its id and its record. Placed slots are in any order; [`Slots::seal_placed`]
    /// follows them, before any allocation.
    pub fn place(&mut self, index: u32, pages: &impl Pages) -> Result<(C::Id, &mut T), Full> {
        if !(C::RESERVED_LOW..=Self::LIMIT).contains(&index) {
            return Err(Full::Limit);
        }
        while index / PER as u32 >= self.made {
            self.grow(pages)?;
        }
        assert_eq!(self.meta(index).1, State::Fresh, "a slot placed once");
        self.set_state(index, State::Live);
        self.high = self.high.max(index + 1);
        Ok(self.taken(index))
    }

    /// End the placing: the slots below the highest placed that were not placed go to their
    /// lanes' free lists, the lowest to be taken first, and each lane's cursor moves past it.
    pub fn seal_placed(&mut self) {
        for index in C::RESERVED_LOW..self.high {
            if self.meta(index).1 == State::Fresh {
                self.set_state(index, State::Free);
                self.push_tail(index);
            }
        }
        for lane in 0..C::LANES {
            self.fresh[lane] = self.fresh[lane].max(Self::lane_start(lane, self.high));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::vec::Vec;

    use super::*;
    use crate::slots::testkit::*;
    use crate::slots::*;

    /// A reserved slot is missed by lookups and skipped by allocations until filled; unreserved,
    /// it goes to the next allocation; drain and reset drop reservations.
    #[test]
    fn reservation() {
        let pages = HostPages::new();
        let mut t = boxed(Slots::<Rec, NtHandle, 8, Inline<4>>::new());
        let r = t.reserve_or_grow(0, &pages).unwrap();
        assert_eq!(r, 4);
        assert!(t.get(r).is_none());
        let (h, _) = t.allocate(0).unwrap();
        assert_eq!(h, 8, "the reserved slot skipped");
        assert!(!t.free(r), "a reservation is not live");
        t.fill(r).unwrap().value = 7;
        assert_eq!(t.get(r).unwrap().value, 7);
        assert!(t.fill(r).is_none(), "filled once");
        let r2 = t.reserve(0).unwrap();
        assert!(t.unreserve(r2));
        assert!(!t.unreserve(r2));
        assert_eq!(
            t.allocate(0).unwrap().0,
            r2,
            "Lifo: the unreserved slot next"
        );
        let r3 = t.reserve(0).unwrap();
        t.drain(|_, _| {});
        assert!(t.fill(r3).is_none() && t.live() == 0);
        let r4 = t.reserve(0).unwrap();
        // SAFETY: the chunks are `pages`', and nothing refers to them.
        unsafe { t.reset(&pages) };
        assert!(t.fill(r4).is_none());
        assert_eq!(pages.held(), 0);
    }

    /// Slots placed at scattered indices; once sealed, the gaps below the highest go first, the
    /// lowest first, then the slots above it.
    #[test]
    fn inheritance() {
        let pages = HostPages::new();
        let mut t = boxed(Slots::<Rec, NtHandle, 4, Inline<8>>::new());
        for index in [9, 2, 5] {
            let (h, rec) = t.place(index, &pages).unwrap();
            assert_eq!(h, index << 2);
            rec.value = index;
        }
        assert_eq!(
            t.place(0, &pages).err(),
            Some(Full::Limit),
            "handle 0 is reserved"
        );
        t.seal_placed();
        let next: Vec<_> = (0..7)
            .map(|_| t.allocate_or_grow(0, &pages).unwrap().0 >> 2)
            .collect();
        assert_eq!(next, [1, 3, 4, 6, 7, 8, 10]);
        assert_eq!(t.get(5 << 2).unwrap().value, 5);
    }
}
