//! Who a process is ([`Identity`]), and the cell that holds it in the process record
//! ([`IdentityCell`]) behind the process lock.

use core::cell::UnsafeCell;

use super::ProcessName;
use crate::mem::phys::PhysAddr;
use crate::sync::spin::SpinLock;

/// Who a process is: set when its record is taken, never changed after (but for smss's parent,
/// named once before it runs: `Process::adopt_by_system`).
#[derive(Clone, Copy)]
pub(super) struct Identity {
    /// The image's name, as its end reports it on COM1.
    pub(super) name: ProcessName,
    /// The process's client id (what GetCurrentProcessId reports, through the TEB): its entry in
    /// the client-id table ([`super::cid`]) until its teardown, the value kept here after.
    pub(super) id: u32,
    /// The process's place in the order of creation: the process listing's order (Windows 2000's
    /// list of active processes, each created process added at its tail), which ids, reused, no
    /// longer give.
    pub(super) serial: u32,
    /// The process's creation time, a FILETIME (ProcessTimes's CreateTime): what tells the
    /// process from a later one that took its client id back when it ended.
    pub(super) created: u64,
    /// The client id of the process that created it (ProcessBasicInformation's
    /// InheritedFromUniqueProcessId): zero for a boot's program, which no process created.
    pub(super) parent_id: u32,
    /// The boot's program the process runs as, its 1-based index in the boot's list (see
    /// `runner`); none for a process another process started. Its end reports by it.
    pub(super) leg: Option<u32>,
    /// The process's object: what a handle to the process names and a wait on it waits for. It
    /// holds the process's own reference until its deletion, and its index is the record's
    /// in the pool.
    pub(super) object: crate::ob::ObjectId,
    /// The process's page-directory frame.
    pub(super) dir_phys: PhysAddr,
}

impl Identity {
    /// A record no process holds.
    pub(super) const NONE: Identity = Identity {
        name: ProcessName::EMPTY,
        id: 0,
        serial: 0,
        created: 0,
        parent_id: 0,
        leg: None,
        object: crate::ob::ObjectId {
            kind: crate::ob::ObjectType::Process,
            index: 0,
            generation: 0,
        },
        dir_phys: PhysAddr::ZERO,
    };
}

/// A process record's identity, written by the pool as it takes the record for a new process and
/// copied out by every read. Nothing names the process during the write — its object was free
/// until the pool took it — but the pool's walks read every record whose object lives, by index,
/// and the object is live before the write: a walk can reach the record while it is written, on
/// this processor or another. So every copy, in or out, is made whole under the cell's spin lock
/// (Windows 2000's process lock, EPROCESS's), taken with interrupts masked
/// ([`SpinLock::acquire_masked`]): the copies are reached from every level, and the lock's holder
/// cannot be interrupted or preempted on its processor while it holds it.
pub(super) struct IdentityCell {
    lock: SpinLock,
    identity: UnsafeCell<Identity>,
}

// SAFETY: the identity is reached only by the copies below, each made whole while its processor
// holds the cell's spin lock and keeping no reference into the cell past the copy; the lock grants
// itself to one processor at a time (its interlocked take), and masked, nothing else on that
// processor runs until the free. Its acquire and release ordering hand one copy's words whole to
// the next. `get_mut`'s exclusive borrow needs no lock.
unsafe impl Sync for IdentityCell {}

impl IdentityCell {
    pub(super) const fn new(identity: Identity) -> Self {
        IdentityCell {
            lock: SpinLock::new(),
            identity: UnsafeCell::new(identity),
        }
    }

    /// The identity, copied out under the process lock (see [`IdentityCell`]).
    pub(super) fn get(&self) -> Identity {
        let _held = self.lock.acquire_masked();
        // SAFETY: the lock is held (see the `Sync` impl), so no write lands inside the copy; no
        // reference into the cell outlives it.
        unsafe { *self.identity.get() }
    }

    /// Write a new process's identity under the process lock (see [`IdentityCell`]). The record
    /// is taken for a new process whose object nothing names yet, so no other write comes; the
    /// walks' reads see the old identity or the new one, whole.
    #[cfg_attr(not(any(test, target_arch = "x86")), allow(dead_code))]
    pub(super) fn renew(&self, identity: Identity) {
        let _held = self.lock.acquire_masked();
        // SAFETY: the lock is held, so no read lands inside the write; no reference into the cell
        // is live.
        unsafe { *self.identity.get() = identity };
    }

    /// The identity, through the record's exclusive borrow: the host tests' setup.
    #[cfg(test)]
    pub(super) fn get_mut(&mut self) -> &mut Identity {
        self.identity.get_mut()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::pcr::pcr;

    /// An identity whose every field says `k`: a copy torn between two writes mixes two values.
    fn stamped(k: u32) -> Identity {
        Identity {
            name: ProcessName::new(&[b'a' + (k % 26) as u8; 15]),
            id: k,
            serial: k,
            created: u64::from(k),
            parent_id: k,
            leg: Some(k),
            object: crate::ob::ObjectId {
                kind: crate::ob::ObjectType::Process,
                index: k as u16,
                generation: (k >> 16) as u16,
            },
            dir_phys: PhysAddr::new(k << 12),
        }
    }

    /// Whether `identity` is one [`stamped`] made, whole.
    fn whole(identity: &Identity) -> bool {
        let k = identity.id;
        identity.serial == k
            && identity.created == u64::from(k)
            && identity.parent_id == k
            && identity.leg == Some(k)
            && identity.object.index == k as u16
            && identity.object.generation == (k >> 16) as u16
            && identity.dir_phys == PhysAddr::new(k << 12)
            && identity.name == ProcessName::new(&[b'a' + (k % 26) as u8; 15])
    }

    /// How many processors (host threads) race, and how many copies each makes. Fewer under Miri.
    const PROCESSORS: u32 = if cfg!(miri) { 4 } else { 8 };
    const COPIES: u32 = if cfg!(miri) { 40 } else { 20_000 };

    /// Writers renewing the identity and readers copying it out on other processors: every copy
    /// is whole, never one write's words mixed with another's.
    #[test]
    fn copies_racing_on_other_processors_stay_whole() {
        let cell = Arc::new(IdentityCell::new(stamped(0)));
        let threads: Vec<_> = (0..PROCESSORS)
            .map(|which| {
                let cell = Arc::clone(&cell);
                std::thread::spawn(move || {
                    if which % 2 == 0 {
                        for n in 0..COPIES {
                            cell.renew(stamped(which * COPIES + n));
                        }
                    } else {
                        for _ in 0..COPIES {
                            assert!(whole(&cell.get()), "a torn identity");
                        }
                    }
                    assert_eq!(pcr().audit(), Ok(()));
                })
            })
            .collect();
        for thread in threads {
            thread.join().expect("a racing processor panicked");
        }
        assert!(whole(&cell.get()));
        assert!(!cell.lock.is_held());
    }

    /// A copy masks interrupts only while it holds the lock, raises nothing, and leaves the lock
    /// free.
    #[test]
    fn a_copy_holds_the_lock_masked_and_frees_it() {
        let cell = IdentityCell::new(stamped(7));
        let enabled = pcr().interrupts_enabled();
        let level = pcr().current();
        cell.renew(stamped(9));
        assert_eq!(cell.get().id, 9);
        assert_eq!(pcr().interrupts_enabled(), enabled);
        assert_eq!(pcr().current(), level);
        assert!(!cell.lock.is_held());
        crate::level::raised::<crate::level::Clock, _>(|_| {
            assert_eq!(cell.get().id, 9, "readable above the dispatch level");
        });
    }
}
