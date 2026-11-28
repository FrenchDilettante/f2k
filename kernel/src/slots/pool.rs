//! [`Slots`]: the pool of records named by ids or handles: its slots, look-ups, frees, iteration
//! and drain. Its free lists, growth and placement are in its submodules.

mod free_lists;
mod growth;
mod placement;

use core::marker::PhantomData;
use core::ptr::NonNull;

pub use growth::{Chunk, Refused};

use super::{pages_of, ChunkDir, Codec, EmptyDir, Full, Match, Paged, Pages, Record, PAGE};
use crate::sync::field::field_ptr;

/// How many slots of `T` a page holds: the `PER` of a pool whose chunk is one page.
pub const fn per_page<T>() -> usize {
    PAGE / core::mem::size_of::<Slot<T>>()
}

/// A slot's state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
enum State {
    /// Never handed out since the chunk's making or the last [`Slots::drain`]; at or above its
    /// lane's cursor, or below the highest placed index until [`Slots::seal_placed`].
    Fresh,
    /// Freed, on its lane's free list.
    Free,
    /// Reserved: missed by lookups, skipped by allocations, until filled or unreserved.
    Reserved,
    Live,
}

/// A slot: its uniqueness count, its state, the next slot on its free list, its record.
#[repr(C)]
struct Slot<T> {
    uniq: u16,
    state: State,
    next: u32,
    value: T,
}

/// No slot: a free list's end.
const NONE: u32 = u32::MAX;

/// A lane's free list, threaded through the slots' `next`: taken at the head, freed onto the head
/// (Lifo) or the tail (Fifo).
#[derive(Clone, Copy)]
struct FreeList {
    head: u32,
    tail: u32,
}

impl FreeList {
    const EMPTY: Self = FreeList {
        head: NONE,
        tail: NONE,
    };
}

/// The uniqueness count after `uniq`: one more, or 1 after `max`. The one rule for a table kept
/// outside a pool too (the font table's faces), so its counts are never 0 either.
pub const fn next_uniq(uniq: u16, max: u16) -> u16 {
    if uniq >= max {
        1
    } else {
        uniq + 1
    }
}

/// A pool of records of `T`, `PER` to a chunk, named by `C`'s ids, its chunks found through `D`.
///
/// The pool's bookkeeping touches a slot's fields one at a time through raw pointers, never a
/// reference to the whole slot, so a reference its owner holds into a record stays valid.
pub struct Slots<T: Record, C: Codec, const PER: usize, D: ChunkDir = Paged> {
    pub(super) chunks: D,
    /// Chunks made: the slots `[0, made × PER)` exist.
    made: u32,
    /// Per lane: the lowest index never handed out.
    fresh: [u32; 2],
    /// Per lane: the freed slots.
    free: [FreeList; 2],
    live: u32,
    /// One past the highest index ever handed out.
    high: u32,
    _records: PhantomData<T>,
    _codec: PhantomData<C>,
}

impl<T: Record, C: Codec, const PER: usize, D: EmptyDir> Slots<T, C, PER, D> {
    /// An empty pool holding its own directory: no chunk made, no page held.
    pub const fn new() -> Self {
        Self::on(D::EMPTY)
    }
}

impl<T: Record, C: Codec, const PER: usize, D: ChunkDir> Slots<T, C, PER, D> {
    /// The pages one chunk takes.
    pub const CHUNK_PAGES: usize = {
        assert!(PER > 0 && C::LANES >= 1 && C::LANES <= 2);
        assert!(core::mem::align_of::<Slot<T>>() <= PAGE);
        assert!(C::MAX_UNIQ >= 1);
        pages_of::<Slot<T>>(PER)
    };
    /// The highest index this pool can hand out: the codec's, or the directory's if lower.
    const LIMIT: u32 = {
        let directory = D::CAPACITY as u64 * PER as u64 - 1;
        if directory < C::MAX_INDEX as u64 {
            directory as u32
        } else {
            C::MAX_INDEX
        }
    };

    /// The lowest index of `lane` at or above `from`.
    const fn lane_start(lane: usize, from: u32) -> u32 {
        let lanes = C::LANES as u32;
        from + (lane as u32 + lanes - from % lanes) % lanes
    }

    /// An empty pool on `chunks`, an empty directory: its own, or one kept apart (a
    /// `&'static Paged`) for readers that resolve without the owner's lock
    /// ([`Slots::address_in`]).
    pub const fn on(chunks: D) -> Self {
        let _ = Self::CHUNK_PAGES;
        Slots {
            chunks,
            made: 0,
            fresh: [
                Self::lane_start(0, C::RESERVED_LOW),
                Self::lane_start(1, C::RESERVED_LOW),
            ],
            free: [FreeList::EMPTY; 2],
            live: 0,
            high: 0,
            _records: PhantomData,
            _codec: PhantomData,
        }
    }

    /// Slot `index` through `chunks`, if its chunk is made.
    fn slot_in(chunks: &impl ChunkDir, index: u32) -> Option<NonNull<Slot<T>>> {
        let base = chunks.chunk(index / PER as u32)?;
        let offset = (index as usize % PER) * core::mem::size_of::<Slot<T>>();
        // SAFETY: a published chunk holds PER slots, so the offset lies inside it.
        Some(unsafe { base.add(offset) }.cast())
    }

    fn slot(&self, index: u32) -> Option<NonNull<Slot<T>>> {
        Self::slot_in(&self.chunks, index)
    }

    /// Slot `index`, whose chunk is made.
    fn at(&self, index: u32) -> *mut Slot<T> {
        self.slot(index).expect("a slot of a made chunk").as_ptr()
    }

    /// Slot `index`'s uniqueness count and state.
    fn meta(&self, index: u32) -> (u16, State) {
        // SAFETY: a made chunk's slot, written whole; its meta is the pool's alone.
        unsafe { Self::meta_at(self.at(index)) }
    }

    /// The uniqueness count and state of the slot at `slot`, read field by field.
    ///
    /// # Safety
    ///
    /// `slot` is a made chunk's slot, written whole, whose meta nothing changes meanwhile.
    unsafe fn meta_at(slot: *mut Slot<T>) -> (u16, State) {
        // SAFETY: the caller's contract.
        let uniq = unsafe { (*slot).uniq };
        // SAFETY: as above.
        let state = unsafe { (*slot).state };
        (uniq, state)
    }

    fn set_uniq(&mut self, index: u32, uniq: u16) {
        // SAFETY: as in `meta`; `&mut self` keeps every other change away.
        unsafe { (*self.at(index)).uniq = uniq };
    }

    fn set_state(&mut self, index: u32, state: State) {
        // SAFETY: as in `set_uniq`.
        unsafe { (*self.at(index)).state = state };
    }

    fn next(&self, index: u32) -> u32 {
        // SAFETY: as in `meta`.
        unsafe { (*self.at(index)).next }
    }

    fn set_next(&mut self, index: u32, next: u32) {
        // SAFETY: as in `set_uniq`.
        unsafe { (*self.at(index)).next = next };
    }

    /// Slot `index`'s record, for the owner.
    fn value(&mut self, index: u32) -> &mut T {
        // SAFETY: a made chunk's slot, written whole; `&mut self` makes this the only reference
        // the pool hands out.
        unsafe { &mut (*self.at(index)).value }
    }

    /// The slot `id` names, live or reserved as `state` asks: its index.
    fn find(&self, id: C::Id, state: State) -> Option<u32> {
        let (index, wanted) = C::decode(id)?;
        if !(C::RESERVED_LOW..=Self::LIMIT).contains(&index) {
            return None;
        }
        let slot = self.slot(index)?;
        // SAFETY: a made chunk's slot, written whole; `&self` keeps the pool's changes away.
        let (uniq, current) = unsafe { Self::meta_at(slot.as_ptr()) };
        let matches = match wanted {
            Match::Exact(asked) => asked == uniq,
            Match::Any => true,
        };
        (current == state && matches).then_some(index)
    }

    /// Slot `index`, just taken live: its id and its record.
    fn taken(&mut self, index: u32) -> (C::Id, &mut T) {
        self.live += 1;
        let (uniq, _) = self.meta(index);
        (C::encode(index, uniq), self.value(index))
    }

    /// A slot of `lane`, live: its id and its record, for the owner to renew. Never takes
    /// memory: [`Full::NoChunk`] when the slot's chunk is not made.
    pub fn allocate(&mut self, lane: usize) -> Result<(C::Id, &mut T), Full> {
        let index = self.take(lane, State::Live)?;
        Ok(self.taken(index))
    }

    /// The live record `id` names; none for a stale, forged or reserved id.
    pub fn get(&self, id: C::Id) -> Option<&T> {
        let index = self.find(id, State::Live)?;
        // SAFETY: a made chunk's slot, written whole; `&self` keeps the pool's changes away.
        Some(unsafe { &(*self.at(index)).value })
    }

    /// [`Slots::get`], to change.
    pub fn get_mut(&mut self, id: C::Id) -> Option<&mut T> {
        let index = self.find(id, State::Live)?;
        Some(self.value(index))
    }

    /// The id of the live slot `index`; none for a slot not live, or not made.
    pub fn id_at(&self, index: u32) -> Option<C::Id> {
        if !(C::RESERVED_LOW..=Self::LIMIT).contains(&index) {
            return None;
        }
        let slot = self.slot(index)?;
        // SAFETY: a made chunk's slot, written whole; `&self` keeps the pool's changes away.
        let (uniq, state) = unsafe { Self::meta_at(slot.as_ptr()) };
        (state == State::Live).then(|| C::encode(index, uniq))
    }

    /// The index `id` names while its slot is live.
    pub fn index_of(&self, id: C::Id) -> Option<u32> {
        self.find(id, State::Live)
    }

    /// Leave a slot of `index` for the next of its lane, its uniqueness count moved on.
    fn release(&mut self, index: u32) {
        let (uniq, _) = self.meta(index);
        self.set_uniq(index, next_uniq(uniq, C::MAX_UNIQ));
        self.set_state(index, State::Free);
        self.push(index);
    }

    /// Free the live slot `id` names: its record stays in place, its count moves on, so `id`
    /// names nothing more. False when `id` names no live slot.
    pub fn free(&mut self, id: C::Id) -> bool {
        let Some(index) = self.find(id, State::Live) else {
            return false;
        };
        self.live -= 1;
        self.release(index);
        true
    }

    /// The live slots' ids and records, in index order.
    pub fn iter(&self) -> impl Iterator<Item = (C::Id, &T)> + '_ {
        self.iter_from(0)
    }

    /// [`Slots::iter`] from slot `start` on: the live slots at `start` and above, in index order.
    pub fn iter_from(&self, start: u32) -> impl Iterator<Item = (C::Id, &T)> + '_ {
        (start.max(C::RESERVED_LOW)..self.high).filter_map(move |index| {
            let slot = self.slot(index)?.as_ptr();
            // SAFETY: a made chunk's slot, written whole; `&self` keeps the pool's changes away.
            let (uniq, state) = unsafe { Self::meta_at(slot) };
            // SAFETY: as above, for the record.
            let value = unsafe { &(*slot).value };
            (state == State::Live).then(|| (C::encode(index, uniq), value))
        })
    }

    /// [`Slots::iter`], to change.
    pub fn iter_mut(&mut self) -> impl Iterator<Item = (C::Id, &mut T)> + '_ {
        let this = &*self;
        (C::RESERVED_LOW..self.high).filter_map(move |index| {
            let slot = this.slot(index)?.as_ptr();
            // SAFETY: a made chunk's slot, written whole; the exclusive borrow of the pool keeps
            // its changes away.
            let (uniq, state) = unsafe { Self::meta_at(slot) };
            // SAFETY: each index is visited once, so the records are distinct, and the exclusive
            // borrow of the pool lasts as long as the iterator.
            let value = unsafe { &mut (*slot).value };
            (state == State::Live).then(|| (C::encode(index, uniq), value))
        })
    }

    /// Back to no slot handed out, with `made` chunks.
    fn restart(&mut self, made: u32) {
        self.made = made;
        self.fresh = [
            Self::lane_start(0, C::RESERVED_LOW),
            Self::lane_start(1, C::RESERVED_LOW),
        ];
        self.free = [FreeList::EMPTY; 2];
        self.live = 0;
        self.high = 0;
    }

    /// Hand every live record to `f`, then empty the pool: every slot fresh again, its count
    /// moved on if it was live or reserved, the chunks kept.
    pub fn drain(&mut self, mut f: impl FnMut(C::Id, &mut T)) {
        for index in C::RESERVED_LOW..self.high {
            let (uniq, state) = self.meta(index);
            if state == State::Live {
                f(C::encode(index, uniq), self.value(index));
            }
            if matches!(state, State::Live | State::Reserved) {
                self.set_uniq(index, next_uniq(uniq, C::MAX_UNIQ));
            }
            self.set_state(index, State::Fresh);
        }
        self.restart(self.made);
    }

    /// Empty the pool and give back its chunks and directory pages, as a new pool: what a pool
    /// that restarts empty does (a process's handle table at its teardown). Live and reserved
    /// slots are discarded, not dropped.
    ///
    /// # Safety
    ///
    /// Every chunk was taken from `pages`, nothing refers to a record any more, and nothing
    /// resolves through the directory meanwhile.
    pub unsafe fn reset(&mut self, pages: &impl Pages) {
        // SAFETY: the caller's contract.
        unsafe { self.chunks.release(Self::CHUNK_PAGES, pages) };
        self.restart(0);
    }

    /// Slot `index`'s record's address, whatever its state; none if its chunk is unmade.
    pub fn address(&self, index: u32) -> Option<NonNull<T>> {
        Self::address_in(&self.chunks, index)
    }

    /// [`Slots::address`] through `chunks`, the directory the pool was built on
    /// ([`Slots::on`]): no borrow of the pool, so a reader without the owner's lock resolves
    /// while the owner changes it.
    pub fn address_in(chunks: &impl ChunkDir, index: u32) -> Option<NonNull<T>> {
        let slot = Self::slot_in(chunks, index)?;
        // SAFETY: a field of a slot, which is not null, so neither is it.
        Some(unsafe { NonNull::new_unchecked(field_ptr!(slot.as_ptr(), Slot<T>, value)) })
    }

    /// The live slots.
    pub fn live(&self) -> u32 {
        self.live
    }

    /// One past the highest index ever handed out.
    pub fn high_water(&self) -> u32 {
        self.high
    }

    /// Set slot `index`'s uniqueness count, to reach the wrap without 65K frees.
    #[cfg(test)]
    fn force_uniq(&mut self, index: u32, uniq: u16) {
        self.set_uniq(index, uniq);
    }
}

impl<T: Record, C: Codec, const PER: usize, D: EmptyDir> Default for Slots<T, C, PER, D> {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use std::vec::Vec;

    use super::*;
    use crate::slots::testkit::*;
    use crate::slots::*;

    /// `id_at` names a live slot's current id, and nothing for a freed, reserved, unmade or
    /// out-of-range slot; `per_page` fills a page with slots and no more.
    #[test]
    fn id_at_names_live_slots_only() {
        let pages = HostPages::new();
        let mut pool = boxed(Slots::<Rec, Small<9, false>, 4, Inline<8>>::new());
        let a = pool.allocate_or_grow(0, &pages).unwrap().0;
        let b = pool.allocate_or_grow(0, &pages).unwrap().0;
        let reserved = pool.reserve(0).unwrap();
        assert_eq!(pool.id_at(0), Some(a));
        assert_eq!(pool.id_at(1), Some(b));
        assert_eq!(pool.id_at(2), None, "reserved");
        assert_eq!(pool.id_at(3), None, "fresh");
        assert_eq!(pool.id_at(4), None, "an unmade chunk");
        assert_eq!(pool.id_at(10), None, "past the limit");
        assert!(pool.free(a));
        assert_eq!(pool.id_at(0), None, "freed");
        assert!(pool.unreserve(reserved));
        let again = pool.allocate(0).unwrap().0;
        assert_eq!(
            (again.index, again.uniq),
            (0, 2),
            "the oldest freed, its count on"
        );
        assert_eq!(pool.id_at(0), Some(again));

        let per = per_page::<Rec>();
        assert!(per * core::mem::size_of::<Slot<Rec>>() <= PAGE);
        assert!((per + 1) * core::mem::size_of::<Slot<Rec>>() > PAGE);
        assert_eq!(
            Slots::<Rec, Small<9, false>, { per_page::<Rec>() }, Paged>::CHUNK_PAGES,
            1
        );
    }

    /// A freed id names nothing; the next id in its slot has the count one more; an id with a
    /// count ahead of its slot's names nothing. A slot's first count is 1.
    #[test]
    fn stale_ids_name_nothing() {
        let pages = HostPages::new();
        let mut pool = boxed(Kernel::<8, 4>::new());
        let (old, _) = pool.allocate_or_grow(0, &pages).unwrap();
        assert_eq!(old.uniq, 1, "a slot's first count");
        assert!(pool.free(old));
        assert!(!pool.free(old), "a freed id frees nothing");
        assert!(pool.get(old).is_none());
        let (new, _) = pool.allocate(0).unwrap();
        assert_eq!(
            (new.index, new.uniq),
            (old.index, 2),
            "the freed slot, counted on"
        );
        assert!(pool.get(old).is_none());
        assert!(pool.get(new).is_some());
        assert!(pool.get(Id::new(new.index, 3)).is_none());
        assert!(pool.get(Id::new(new.index, 0)).is_none(), "0 names nothing");
    }

    /// A slot's count wraps from the codec's highest to 1, never 0 nor a wildcard.
    #[test]
    fn counts_wrap_to_1() {
        let pages = HostPages::new();
        let mut user = boxed(Slots::<Rec, UserHandle, 8, Inline<4>>::new());
        let h = user.allocate_or_grow(1, &pages).unwrap().0;
        user.force_uniq(h & 0xFFFF, 0xFFFE);
        let h = (h & 0xFFFF) | 0xFFFE_0000;
        assert!(user.get(h).is_some());
        assert!(user.free(h));
        assert_eq!(user.allocate(1).unwrap().0, (h & 0xFFFF) | 0x1_0000);
        assert!(user.get(h).is_none());

        let mut gdi = boxed(Slots::<Rec, GdiHandle, 8, Inline<4>>::new());
        let g = gdi.allocate_or_grow(0, &pages).unwrap().0;
        assert_eq!(g, 0x0100_0001);
        gdi.force_uniq(1, 0xFF);
        assert!(gdi.free(0xFF00_0001));
        assert_eq!(gdi.allocate(0).unwrap().0, 0x0100_0001);

        let mut kernel = boxed(Kernel::<8, 4>::new());
        let k = kernel.allocate_or_grow(0, &pages).unwrap().0;
        kernel.force_uniq(k.index as u32, 0xFFFE);
        assert!(kernel.free(Id::new(k.index, 0xFFFE)));
        assert_eq!(kernel.allocate(0).unwrap().0, Id::new(k.index, 1));
    }

    /// The live slots, in index order across chunks; drain empties; reset gives back every page.
    #[test]
    fn iteration_drain_and_reset() {
        let pages = HostPages::new();
        let mut t = boxed(Kernel::<4, 8>::new());
        let ids: Vec<_> = (0..11)
            .map(|_| t.allocate_or_grow(0, &pages).unwrap().0)
            .collect();
        for i in [0, 5, 6, 10] {
            t.free(ids[i]);
        }
        let seen: Vec<_> = t.iter().map(|(id, rec)| (id.index, rec.index)).collect();
        let expected: Vec<_> = [1u16, 2, 3, 4, 7, 8, 9]
            .iter()
            .map(|&i| (i, i as u32))
            .collect();
        assert_eq!(seen, expected);
        for (id, rec) in t.iter_mut() {
            rec.value = id.index as u32 + 100;
        }
        let mut drained = Vec::new();
        t.drain(|id, rec| drained.push((id.index, rec.value)));
        assert_eq!(drained.len(), 7);
        assert!(drained.iter().all(|&(i, v)| v == i as u32 + 100));
        assert_eq!((t.live(), t.iter().count()), (0, 0));
        let (again, _) = t.allocate(0).unwrap();
        assert_eq!(
            (again.index, again.uniq),
            (0, 2),
            "a drained pool starts over, counts kept"
        );
        assert!(t.get(ids[1]).is_none(), "a drained id names nothing");
        assert_eq!(pages.held(), 3);
        // SAFETY: the chunks are `pages`', and nothing refers to them.
        unsafe { t.reset(&pages) };
        assert_eq!(pages.held(), 0);
        assert_eq!(t.allocate(0).err(), Some(Full::NoChunk));
    }
}
