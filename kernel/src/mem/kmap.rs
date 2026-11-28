//! The kernel half's page mappings, changed under the PFN lock.
//!
//! Past the boot, the kernel windows' entries change at every thread create and exit (the gate
//! stacks), at every nonpaged pool block's allocation and release, and at a driver image's load and
//! unload. Each change checks the entry, then stores it (a map wants the page unmapped, an unmap
//! wants it mapped), in tables every directory shares, so every processor walks them. Windows 2000
//! makes these changes holding the PFN lock (MmPfnLock); F2K's is the memory manager's database
//! cell's lock (S1), which [`super::with_database`] takes at the high level. [`map`] and [`unmap`]
//! reach the live entries only through [`Locked`], which only that lock's holder can make: the
//! check and the store are one step on every processor, and no other processor's store can come
//! between them.
//!
//! An unmap flushes the page from every processor's TLB ([`tlb::flush_single`],
//! [`Reach::AllProcessors`]) while the lock is still held, so the frame its caller then releases is
//! unreachable everywhere before anyone can reuse it (phase 4 puts the shootdown there).

use super::phys::PhysAddr;
use super::pte::Pte;
use super::tlb::{self, Reach};

/// The kernel half's page-table entries as a check-and-store reaches them: the live tables (with
/// the PFN lock held, [`Locked`]) or a test's.
pub trait KernelEntries {
    /// The entry for the page at `va`; none when its window has no table.
    fn entry(&self, va: u32) -> Option<Pte>;

    /// Store `entry` as the page at `va`'s (its window has a table).
    fn store(&mut self, va: u32, entry: Pte);
}

/// Install `entry` at the kernel page `va`, which is not mapped.
///
/// # Panics
///
/// `va` is mapped already.
pub fn map(entries: &mut impl KernelEntries, va: u32, entry: Pte) {
    assert!(
        !entries.entry(va).is_some_and(Pte::present),
        "kernel page already mapped"
    );
    entries.store(va, entry);
    // Not present before, so no processor holds a translation of it: the local flush is the one
    // the map has always made.
    tlb::flush_single(va, Reach::ThisProcessor);
}

/// Remove the kernel page `va`'s mapping and flush it from every processor's TLB: the frame it
/// named, the caller's to release.
///
/// # Panics
///
/// Nothing is mapped at `va`.
pub fn unmap(entries: &mut impl KernelEntries, va: u32) -> PhysAddr {
    let entry = entries
        .entry(va)
        .filter(|entry| entry.present())
        .expect("kernel page not mapped");
    entries.store(va, Pte::EMPTY);
    tlb::flush_single(va, Reach::AllProcessors);
    entry.frame()
}

/// The current directory's kernel-half entries, through its self-map, with the PFN lock held: made
/// only from the frame database, which on the target lives nowhere but in the memory manager's
/// database, so only inside its borrow, which holds the database cell's lock. The kernel half's
/// tables are shared, so the current directory's entries are every directory's.
#[cfg(target_arch = "x86")]
pub struct Locked<'a> {
    _pfn_lock: core::marker::PhantomData<&'a mut super::frame::FrameDb>,
}

#[cfg(target_arch = "x86")]
impl<'a> Locked<'a> {
    /// The entries, for as long as `frames` (the PFN lock's proof) is lent.
    pub fn new(_frames: &'a mut super::frame::FrameDb) -> Self {
        Locked {
            _pfn_lock: core::marker::PhantomData,
        }
    }
}

#[cfg(target_arch = "x86")]
impl KernelEntries for Locked<'_> {
    fn entry(&self, va: u32) -> Option<Pte> {
        super::paging::self_map::pte(va)
    }

    fn store(&mut self, va: u32, entry: Pte) {
        super::paging::self_map::set_pte(va, entry);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::level::{raised, High, LevelCell};
    use crate::mem::paging::PAGE_SIZE;
    use crate::mem::tlb::{take_flushes, Flush};

    /// The pages the tests map: a window's first eight.
    const BASE: u32 = 0xA400_0000;
    const PAGES: usize = 8;

    /// A table of eight kernel pages from [`BASE`]; the window past them has none.
    struct Table([Pte; PAGES]);

    impl Table {
        const fn new() -> Self {
            Table([Pte::EMPTY; PAGES])
        }

        fn slot(va: u32) -> Option<usize> {
            let index = (va.checked_sub(BASE)? / PAGE_SIZE) as usize;
            (index < PAGES).then_some(index)
        }
    }

    impl KernelEntries for Table {
        fn entry(&self, va: u32) -> Option<Pte> {
            Table::slot(va).map(|index| self.0[index])
        }

        fn store(&mut self, va: u32, entry: Pte) {
            self.0[Table::slot(va).expect("a page with a table")] = entry;
        }
    }

    fn frame(n: u32) -> PhysAddr {
        PhysAddr::new(0x0080_0000 + n * PAGE_SIZE)
    }

    /// A map stores the entry and flushes the page locally (nothing cached it); an unmap clears it,
    /// flushes it from every processor, and hands back the frame.
    #[test]
    fn a_map_flushes_locally_and_an_unmap_everywhere() {
        let mut table = Table::new();
        take_flushes();
        map(&mut table, BASE + PAGE_SIZE, Pte::kernel_rw(frame(3)));
        assert_eq!(table.0[1], Pte::kernel_rw(frame(3)));
        assert_eq!(unmap(&mut table, BASE + PAGE_SIZE), frame(3));
        assert_eq!(table.0[1], Pte::EMPTY);
        assert_eq!(
            take_flushes(),
            [
                Flush::Single(BASE + PAGE_SIZE, Reach::ThisProcessor),
                Flush::Single(BASE + PAGE_SIZE, Reach::AllProcessors),
            ]
        );
    }

    /// The check refuses a second map of a mapped page, and stores nothing.
    #[test]
    #[should_panic(expected = "kernel page already mapped")]
    fn a_mapped_page_is_not_mapped_again() {
        let mut table = Table::new();
        map(&mut table, BASE, Pte::kernel_rw(frame(1)));
        map(&mut table, BASE, Pte::kernel_rw(frame(2)));
    }

    /// The check refuses an unmap of a page nothing maps, its window's table present or not.
    #[test]
    #[should_panic(expected = "kernel page not mapped")]
    fn an_unmapped_page_is_not_unmapped() {
        unmap(&mut Table::new(), BASE + 2 * PAGE_SIZE);
    }

    /// Processors (host threads) mapping and unmapping the same pages, each check-and-store under
    /// the database cell's lock as the target's [`Locked`] is: no check is overtaken by another
    /// processor's store (the checks would panic), every map and unmap flushes once, and what is
    /// left mapped is exactly the maps the unmaps did not undo.
    #[test]
    fn processors_editing_the_same_entries_under_the_lock_never_overtake_a_check() {
        const PROCESSORS: usize = if cfg!(miri) { 3 } else { 6 };
        const STEPS: u32 = if cfg!(miri) { 40 } else { 5_000 };
        static DATABASE: LevelCell<High, Table> = LevelCell::new(Table::new());
        let threads: std::vec::Vec<_> = (0..PROCESSORS as u32)
            .map(|processor| {
                std::thread::spawn(move || {
                    let (mut maps, mut unmaps) = (0u32, 0u32);
                    for step in 0..STEPS {
                        let va =
                            BASE + (step.wrapping_mul(7) + processor) % PAGES as u32 * PAGE_SIZE;
                        raised::<High, _>(|high| {
                            let mut table = DATABASE.get(high);
                            if table.entry(va).is_some_and(Pte::present) {
                                core::hint::spin_loop();
                                unmap(&mut *table, va);
                                unmaps += 1;
                            } else {
                                core::hint::spin_loop();
                                map(&mut *table, va, Pte::kernel_rw(frame(processor)));
                                maps += 1;
                            }
                        });
                    }
                    let flushes = take_flushes();
                    let everywhere = flushes
                        .iter()
                        .filter(|flush| matches!(flush, Flush::Single(_, Reach::AllProcessors)))
                        .count();
                    assert_eq!(flushes.len() as u32, maps + unmaps, "one flush per change");
                    assert_eq!(everywhere as u32, unmaps, "every unmap flushes everywhere");
                    (maps, unmaps)
                })
            })
            .collect();
        let (maps, unmaps) = threads
            .into_iter()
            .map(|thread| thread.join().expect("a processor panicked"))
            .fold((0, 0), |(maps, unmaps), (m, u)| (maps + m, unmaps + u));
        let mapped = raised::<High, _>(|high| {
            DATABASE
                .get(high)
                .0
                .iter()
                .filter(|entry| entry.present())
                .count() as u32
        });
        assert_eq!(maps - unmaps, mapped);
        assert_eq!(maps + unmaps, PROCESSORS as u32 * STEPS);
    }
}
