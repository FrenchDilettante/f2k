//! The UHCI driver's per-controller slots: a fixed table of `N` slots in one static, each handed
//! out to at most one claimed controller for good.
//!
//! A probe claims a slot first ([`SlotTable::claim`], an atomic compare-exchange on the slot's
//! own flag, so two probes on two processors never get the same slot), learns its index (the
//! controller's registration index), and either commits it ([`Claim::commit`], which hands out
//! the slot's `&'static mut` once) when the node is claimed, or drops the claim when the node is
//! left unclaimed — the slot, never touched, is free again for the next node. When every slot is
//! committed or held, [`SlotTable::claim`] answers none.

use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicBool, Ordering};

/// `N` slots of `T`, each claimed through its own flag.
pub struct SlotTable<T, const N: usize> {
    /// One flag per slot: set while a claim holds the slot, and for good once it is committed.
    claimed: [AtomicBool; N],
    /// The slots. Each is reached only through the one claim that set its flag, by a pointer to
    /// that element alone: no reference to the whole array is ever made.
    values: UnsafeCell<[T; N]>,
}

// SAFETY: a slot is reached only through the claim that set its flag (the compare-exchange lets
// exactly one claim through per slot, on any processor), so each slot has one user; `T: Send`
// because that user may be on any thread.
unsafe impl<T: Send, const N: usize> Sync for SlotTable<T, N> {}

impl<T, const N: usize> SlotTable<T, N> {
    /// A table holding `values`, no slot claimed.
    pub const fn new(values: [T; N]) -> Self {
        SlotTable {
            claimed: [const { AtomicBool::new(false) }; N],
            values: UnsafeCell::new(values),
        }
    }

    /// The first free slot, held by the returned claim; none when every slot is held or
    /// committed.
    pub fn claim(&'static self) -> Option<Claim<T, N>> {
        (0..N)
            .find(|&index| {
                self.claimed[index]
                    .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
                    .is_ok()
            })
            .map(|index| Claim { table: self, index })
    }
}

/// One held slot: committed with [`Claim::commit`], or given back by the drop.
pub struct Claim<T: 'static, const N: usize> {
    table: &'static SlotTable<T, N>,
    index: usize,
}

impl<T, const N: usize> Claim<T, N> {
    /// The slot's index in the table.
    pub fn index(&self) -> usize {
        self.index
    }

    /// Keep the slot for good: its flag stays set, and the slot is handed out, exclusively.
    pub fn commit(self) -> &'static mut T {
        // A pointer to this element alone (no reference to the array is made).
        let slot = self.table.values.get().cast::<T>().wrapping_add(self.index);
        // The flag stays set: the drop that would clear it does not run.
        core::mem::forget(self);
        // SAFETY: `index < N`, so `slot` points at an element of the table's array, which lives
        // for 'static. This claim's compare-exchange set the slot's flag, and nothing clears it
        // now that the claim is forgotten, so no other claim reaches this slot; the claim is
        // consumed here, so this is the one reference to it there will ever be.
        unsafe { &mut *slot }
    }
}

impl<T, const N: usize> Drop for Claim<T, N> {
    /// Give the slot back, untouched: the next claim may take it.
    fn drop(&mut self) {
        self.table.claimed[self.index].store(false, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table<const N: usize>() -> &'static SlotTable<u32, N> {
        Box::leak(Box::new(SlotTable::new([0; N])))
    }

    #[test]
    fn claims_hand_out_each_slot_once_then_none() {
        let table = table::<4>();
        let claims: Vec<_> = (0..4)
            .map(|_| table.claim().expect("a free slot"))
            .collect();
        let indices: Vec<_> = claims.iter().map(Claim::index).collect();
        assert_eq!(indices, [0, 1, 2, 3]);
        assert!(table.claim().is_none(), "every slot is held");
    }

    #[test]
    fn a_dropped_claim_frees_its_slot() {
        let table = table::<2>();
        let first = table.claim().unwrap();
        let second = table.claim().unwrap();
        assert_eq!((first.index(), second.index()), (0, 1));
        drop(first);
        let again = table.claim().expect("the dropped slot is free");
        assert_eq!(again.index(), 0);
        assert!(table.claim().is_none());
    }

    #[test]
    fn a_committed_slot_stays_taken_and_each_is_its_own() {
        let table = table::<3>();
        let a = table.claim().unwrap().commit();
        // A probe that fails gives its slot back: the next node gets it.
        let failed = table.claim().unwrap();
        assert_eq!(failed.index(), 1);
        drop(failed);
        let b = table.claim().unwrap();
        assert_eq!(b.index(), 1);
        let b = b.commit();
        let c = table.claim().unwrap().commit();
        assert!(
            table.claim().is_none(),
            "committed slots are never handed out again"
        );
        *a = 10;
        *b = 20;
        *c = 30;
        assert_eq!((*a, *b, *c), (10, 20, 30));
    }

    #[test]
    fn a_full_table_answers_none_without_panicking() {
        let table = table::<1>();
        let _only = table.claim().unwrap().commit();
        for _ in 0..3 {
            assert!(table.claim().is_none());
        }
    }

    #[test]
    fn concurrent_claims_never_share_a_slot() {
        const N: usize = 8;
        let table = table::<N>();
        let handles: Vec<_> = (0..16)
            .map(|_| std::thread::spawn(move || table.claim().map(Claim::commit)))
            .collect();
        let mut seen: Vec<usize> = Vec::new();
        for handle in handles {
            if let Some(slot) = handle.join().unwrap() {
                // Each winner owns its slot exclusively: mark it, and record which one it was.
                *slot += 1;
                let base = table.values.get().cast::<u32>().addr();
                let index = (core::ptr::from_mut(slot).addr() - base) / size_of::<u32>();
                seen.push(index);
            }
        }
        seen.sort_unstable();
        assert_eq!(seen, (0..N).collect::<Vec<_>>());
    }
}
