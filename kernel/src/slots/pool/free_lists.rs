//! A pool's free lists: where a freed slot goes, and which slot an allocation takes.

use super::{Slots, State, NONE};
use crate::slots::{ChunkDir, Codec, Full, Record, Reuse};

impl<T: Record, C: Codec, const PER: usize, D: ChunkDir> Slots<T, C, PER, D> {
    pub(super) fn push(&mut self, index: u32) {
        let lane = index as usize % C::LANES;
        match C::REUSE {
            Reuse::Lifo => {
                let head = self.free[lane].head;
                self.set_next(index, head);
                self.free[lane].head = index;
                if head == NONE {
                    self.free[lane].tail = index;
                }
            }
            Reuse::Fifo => self.push_tail(index),
            Reuse::Lowest => self.push_sorted(index),
        }
    }

    /// Free `index` into its lane's list, which is kept in ascending order. An index above the
    /// list's last goes on its end without the walk: frees in ascending order (a program
    /// destroying its windows in the order it made them) would otherwise walk the whole list each.
    fn push_sorted(&mut self, index: u32) {
        let lane = index as usize % C::LANES;
        let tail = self.free[lane].tail;
        if tail != NONE && tail < index {
            self.push_tail(index);
            return;
        }
        let mut before = NONE;
        let mut after = self.free[lane].head;
        while after != NONE && after < index {
            before = after;
            after = self.next(after);
        }
        self.set_next(index, after);
        match before {
            NONE => self.free[lane].head = index,
            before => self.set_next(before, index),
        }
        if after == NONE {
            self.free[lane].tail = index;
        }
    }

    pub(super) fn push_tail(&mut self, index: u32) {
        let lane = index as usize % C::LANES;
        self.set_next(index, NONE);
        match self.free[lane].tail {
            NONE => self.free[lane].head = index,
            tail => self.set_next(tail, index),
        }
        self.free[lane].tail = index;
    }

    /// The next slot of `lane`: its free list's head, else its cursor's, now in `state`.
    pub(super) fn take(&mut self, lane: usize, state: State) -> Result<u32, Full> {
        assert!(lane < C::LANES, "a lane of the codec's");
        let index = match self.free[lane].head {
            NONE => {
                let index = self.fresh[lane];
                if index > Self::LIMIT {
                    return Err(Full::Limit);
                }
                if index / PER as u32 >= self.made {
                    return Err(Full::NoChunk);
                }
                self.fresh[lane] = index + C::LANES as u32;
                index
            }
            head => {
                let next = self.next(head);
                self.free[lane].head = next;
                if next == NONE {
                    self.free[lane].tail = NONE;
                }
                head
            }
        };
        self.set_state(index, state);
        self.high = self.high.max(index + 1);
        Ok(index)
    }
}

#[cfg(test)]
mod tests {
    use std::vec::Vec;

    use super::*;
    use crate::slots::testkit::*;
    use crate::slots::*;

    /// Lifo takes the slot freed last first; Fifo the one freed first.
    #[test]
    fn reuse_orders() {
        let pages = HostPages::new();
        let mut lifo = boxed(Slots::<Rec, Small<99, true>, 8, Inline<4>>::new());
        let mut fifo = boxed(Slots::<Rec, Small<99, false>, 8, Inline<4>>::new());
        let l: Vec<_> = (0..4)
            .map(|_| lifo.allocate_or_grow(0, &pages).unwrap().0)
            .collect();
        let f: Vec<_> = (0..4)
            .map(|_| fifo.allocate_or_grow(0, &pages).unwrap().0)
            .collect();
        for i in [1, 3, 0] {
            assert!(lifo.free(l[i]));
            assert!(fifo.free(f[i]));
        }
        let lifo: Vec<_> = (0..4).map(|_| lifo.allocate(0).unwrap().0.index).collect();
        let fifo: Vec<_> = (0..4).map(|_| fifo.allocate(0).unwrap().0.index).collect();
        assert_eq!(lifo, [0, 3, 1, 4]);
        assert_eq!(fifo, [1, 3, 0, 4]);
    }

    /// Lowest takes the lowest freed slot first, whatever the order of the frees, then the fresh
    /// ones: the fixed arrays' "lowest free record".
    #[test]
    fn lowest_reuse_takes_the_lowest_free_slot() {
        let pages = HostPages::new();
        let mut pool = boxed(Slots::<Rec, LowestFirst<()>, 4, Inline<8>>::new());
        let ids: Vec<_> = (0..10)
            .map(|_| pool.allocate_or_grow(0, &pages).unwrap().0)
            .collect();
        for i in [7, 2, 9, 0, 5] {
            assert!(pool.free(ids[i]));
        }
        let taken: Vec<_> = (0..7)
            .map(|_| pool.allocate_or_grow(0, &pages).unwrap().0.index)
            .collect();
        assert_eq!(taken, [0, 2, 5, 7, 9, 10, 11]);
        // Frees between takes are sorted in too.
        assert!(pool.free(ids[3]));
        assert!(pool.free(ids[1]));
        assert_eq!(pool.allocate(0).unwrap().0.index, 1);
        assert!(pool.free(ids[6]));
        assert_eq!(pool.allocate(0).unwrap().0.index, 3);
        assert_eq!(pool.allocate(0).unwrap().0.index, 6);
        let (fresh, _) = pool.allocate_or_grow(0, &pages).unwrap();
        assert_eq!((fresh.index, fresh.uniq), (12, 1), "a fresh slot");
    }

    /// Lowest's frees in ascending order go on the list's end, and a lower one freed after them
    /// still sorts in: the order taken is the lowest first either way.
    #[test]
    fn lowest_reuse_sorts_ascending_frees_too() {
        let pages = HostPages::new();
        let mut pool = boxed(Slots::<Rec, LowestFirst<()>, 4, Inline<8>>::new());
        let ids: Vec<_> = (0..10)
            .map(|_| pool.allocate_or_grow(0, &pages).unwrap().0)
            .collect();
        for i in [3, 4, 6, 8, 1] {
            assert!(pool.free(ids[i]));
        }
        let taken: Vec<_> = (0..5).map(|_| pool.allocate(0).unwrap().0.index).collect();
        assert_eq!(taken, [1, 3, 4, 6, 8]);
    }

    /// The USER table: windows take even slots, the other kinds odd ones and even ones once no odd
    /// is left; the slot freed last of a kind's lane goes first. Its handles' low word is the
    /// index, the high word the count from 1, with 0 and 0xFFFF naming the live object.
    mod user {
        use super::*;

        type Table = Slots<Rec, UserHandle, 512, Inline<128>>;

        fn window(t: &mut Table, pages: &HostPages) -> u32 {
            t.allocate_or_grow(0, pages).unwrap().0
        }

        fn other(t: &mut Table, pages: &HostPages) -> u32 {
            match t.allocate_or_grow(1, pages) {
                Err(Full::Limit) => t.allocate_or_grow(0, pages).unwrap().0,
                other => other.unwrap().0,
            }
        }

        #[test]
        fn kinds_share_the_slots() {
            let pages = HostPages::new();
            let mut t = boxed(Table::new());
            let (m, c) = (other(&mut t, &pages), other(&mut t, &pages));
            assert_eq!((m, c), (0x1_0001, 0x1_0003));
        }

        #[test]
        fn reuse_moves_the_count_and_the_wildcards_name_the_live_object() {
            let pages = HostPages::new();
            let mut t = boxed(Table::new());
            let c = other(&mut t, &pages);
            assert!(t.free(c));
            assert!(!t.free(c));
            let m = other(&mut t, &pages);
            assert_eq!(m, c + 0x1_0000, "the slot just freed, its count one more");
            assert!(
                t.get(c).is_none(),
                "the destroyed first handle names nothing"
            );
            assert!(
                t.get(m & 0xFFFF).is_some(),
                "high word 0 names the live object"
            );
            assert!(t.get(m | 0xFFFF_0000).is_some(), "so does 0xFFFF");
            assert!(t.get(m + 0x1_0000).is_none());
            assert!(t.get(0).is_none() && t.get(0xFFFF_0000).is_none(), "slot 0");
        }

        #[test]
        #[cfg_attr(miri, ignore)]
        fn windows_take_the_even_slots() {
            let pages = HostPages::new();
            let mut t = boxed(Table::new());
            let w = window(&mut t, &pages);
            assert_eq!(w, 0x1_0002);
            t.free(w);
            let m = other(&mut t, &pages);
            assert_eq!(m, 0x1_0001, "a fresh odd slot, the window's left");
            t.free(m);
            assert_eq!(
                window(&mut t, &pages),
                w + 0x1_0000,
                "the window's, not the menu's"
            );
            assert_eq!(other(&mut t, &pages), m + 0x1_0000, "the menu's");
            let mut odd = 0;
            while t.fresh[1] <= UserHandle::MAX_INDEX {
                other(&mut t, &pages);
                odd += 1;
            }
            assert_eq!(odd, 0x8000 - 1);
            assert_eq!(
                other(&mut t, &pages),
                0x1_0004,
                "an even slot once no odd is left"
            );
        }
    }
}
