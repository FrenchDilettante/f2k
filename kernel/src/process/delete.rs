//! A process's deletion with its object (PspProcessDelete): its handles, its views and its whole
//! address space, read through the scratch window and released frame by frame.

#[cfg(target_arch = "x86")]
use super::eprocess::locked;
use super::Process;
#[cfg(target_arch = "x86")]
use super::{cid, pool};
#[cfg(target_arch = "x86")]
use crate::mem::paging;
use crate::mem::phys::PhysAddr;
use crate::mem::pte::EntryWord;
#[cfg(target_arch = "x86")]
use crate::mem::quota::CommitQuota;

#[cfg(target_arch = "x86")]
impl Process {
    /// Delete the process with its object, as Windows 2000 deletes one (PspProcessDelete): its
    /// handles close, its views and its whole address space go, then its own reference on its
    /// object, which takes the object and the record with it (see [`Process::release_contents`]).
    /// For a process that never had a thread whose creation was refused after its address space
    /// was built: no handle to it exists, so nothing else references the object. Every other
    /// deletion waits for the object's last reference beside the process's own
    /// ([`delete_if_unreferenced`]). Once: a second call does nothing.
    pub fn delete(&self) {
        if self.release_contents() {
            release_record(self);
        }
    }

    /// The deletion's work, short of the object's references: its handles (a process that never
    /// had a thread may hold inherited ones; an ended one closed its own at its end), then its
    /// views and its whole address space, the directory last — whatever a service of another
    /// process committed in it after its end among them (Windows 2000's
    /// MmDeleteProcessAddressSpace, at the object's deletion): a service that found the process
    /// running may attach to it, and commit, after its last thread's exit and its reap. Nothing
    /// signals and nothing reports: only a last thread's exit ends a process. Runs on the calling
    /// thread, detached from the process (the directory goes here): no thread runs on the
    /// directory any more — none ever did, or the reap followed the last one's end — and nothing
    /// else references the object, so no thread attaches to it. Returns whether this call did the
    /// work: false once the deletion has begun.
    fn release_contents(&self) -> bool {
        assert!(
            self.stack_count() == 0 && (self.torn_down() || !self.has_main_thread()),
            "a deleted process has no thread: it never had one, or its reap has run"
        );
        assert_eq!(
            self.attach_count(),
            0,
            "a deleted process has no thread attached to its address space"
        );
        if locked(&self.state, |state| {
            core::mem::replace(&mut state.deleting, true)
        }) {
            return false;
        }
        // A process never reaped (it never had a thread) gives its id back here; a reaped one gave
        // it back at its teardown.
        self.give_back_id();
        self.release_handles();
        // A token opened after the process's end (or on one that never had a thread) goes with
        // the deletion; an ended process let go of its own at its end.
        crate::ob::release_process_token(self.object());
        // One that never had a thread leaves the console its creator gave it (an ended one
        // left at its end).
        #[cfg(target_arch = "x86")]
        crate::csr::disconnect(self.object());
        // The charge the process still held goes with its address space, out of the system's
        // total committed pages.
        let charged = self.with_space(|space| {
            let limit = space.quota.limit();
            core::mem::replace(&mut space.quota, CommitQuota::new(limit)).charged()
        });
        if charged > 0 {
            crate::mem::note_commit_charge_pages(-((charged / paging::PAGE_SIZE as u64) as i32));
        }
        // The working set goes with the address space's pages: every entry names a page the walk
        // below releases.
        self.clear_working_set();
        release_address_space_of(self);
        locked(&self.state, |state| state.torn_down = true);
        true
    }

    /// The process's client id goes back to the table ([`cid`]), if it still names the process: at
    /// its teardown, once its GDI objects and windows are gone (see [`super::reaper::teardown`]),
    /// or at the deletion of a process never reaped — one that never had a thread, so never made a
    /// GDI object its id would stand for — or abandoned. A second call finds the id free, or
    /// another process's, and does nothing.
    pub(super) fn give_back_id(&self) {
        cid::destroy(self.id(), cid::Named::Object(self.object()));
    }

    /// Whether the deletion of the process has begun: its client id names nothing from then on.
    pub fn deleting(&self) -> bool {
        locked(&self.state, |state| state.deleting)
    }
}

// --- Teardown -------------------------------------------------------------
//
// A process whose last thread has ended is torn down by the idle thread, on the boot stack and the
// boot address space (the switch to the idle thread loaded it): every frame the process owned is
// released, and the directory frame last. The walk reads the dead directory through the scratch
// window — it is not mapped anywhere, and must not be: the kernel never runs on a directory being
// freed.

/// Walk the process directory at `dir_phys` and release everything it owns exclusively: every
/// committed PTE's data frame in the user windows — present, or committed but inaccessible (a
/// no-access or guard page still names its frame) — and their page tables. The shared kernel half
/// (the kernel stack region's tables among it, the gate stacks being the threads') is never
/// touched, and the directory frame is the caller's, last.
///
/// The directory and each table are read [`WALK_CHUNK`] entries at a time
/// (`read_entries(table, first, out)` fills `out` with the entries from `first` on): on the
/// target, one pointing of the scratch window each, where an entry at a time took one per entry,
/// more than five thousand for the smallest process.
pub fn release_address_space(
    dir_phys: PhysAddr,
    read_entries: impl Fn(PhysAddr, usize, &mut [EntryWord]),
    mut release: impl FnMut(PhysAddr),
) {
    use crate::mem::paging::{KERNEL_HALF_START, PT_ENTRIES};
    use crate::mem::pte::Pte;
    let mut pdes: [EntryWord; WALK_CHUNK] = [0; WALK_CHUNK];
    let mut ptes: [EntryWord; WALK_CHUNK] = [0; WALK_CHUNK];
    for first_window in (0..KERNEL_HALF_START).step_by(WALK_CHUNK) {
        let windows = &mut pdes[..WALK_CHUNK.min(KERNEL_HALF_START - first_window)];
        read_entries(dir_phys, first_window, windows);
        for &pde in windows.iter() {
            let pde = Pte::from_raw(pde);
            if !pde.present() {
                continue;
            }
            let table = pde.frame();
            for first in (0..PT_ENTRIES).step_by(WALK_CHUNK) {
                read_entries(table, first, &mut ptes);
                for &pte in ptes.iter() {
                    if crate::mem::vm::names_frame(pte) {
                        release(Pte::from_raw(pte).frame());
                    }
                }
            }
            release(table);
        }
    }
}

/// How many directory or table entries the teardown walk reads at once
/// ([`release_address_space`]): a buffer the reaping thread's stack holds, a divisor of the
/// table's entries.
const WALK_CHUNK: usize = 128;

const _: () = assert!(crate::mem::paging::PT_ENTRIES.is_multiple_of(WALK_CHUNK));

/// Release every frame a finished process owns: the address space, and the directory frame last of
/// all. Its threads' gate stacks are not among them: every thread has ended by now, its stack
/// released by the system's kernel stacks (the last exit's parked one, by the caller before this,
/// unless another exit or creation already did).
///
/// # Panics
///
/// A thread is still attached: teardown follows the last thread's end, never precedes it.
pub fn release_process(
    process: &Process,
    read_entries: impl Fn(PhysAddr, usize, &mut [EntryWord]),
    mut release: impl FnMut(PhysAddr),
) {
    assert_eq!(
        process.stack_count(),
        0,
        "teardown of a process with attached threads"
    );
    let dir_phys = process.dir_phys();

    // User data frames and their tables from the walk, then the directory itself.
    release_address_space(dir_phys, read_entries, &mut release);
    release(dir_phys);
}

/// Step 5: delete the process whose object `id` is, once nothing beside the process's own
/// reference holds it — when it is reaped (see [`super::reaper::teardown`]), or when it never had a
/// thread (see [`super::threads::delete_if_abandoned`]) — as Windows 2000 deletes a process with
/// its object ([`Process::delete`]): its whole address space goes, whatever was committed in it
/// after its end. The deletion is claimed in one hold of the directory, which takes a reference for
/// it: a second caller (the reap and a handle's close, racing) finds the object held, and the
/// record stays the process's until the deletion's end drops the claim and the process's own
/// reference together. Nothing is done while another reference holds the object: its release calls
/// here again.
#[cfg(target_arch = "x86")]
pub fn delete_if_unreferenced(id: crate::ob::ObjectId) {
    if !crate::ob::locked(|directory| directory.claim_deletion(id)) {
        return;
    }
    // The claim holds the object, so the record at its index is its process's.
    pool::record(id.index).release_contents();
    crate::ob::locked(|directory| directory.end_claimed_deletion(id));
}

/// The deletion's address space: every frame the process owns goes (see [`release_process`]); the
/// reap released the parked gate stack before it. The process is torn down in place: its record
/// holds absolute addresses into itself.
#[cfg(target_arch = "x86")]
fn release_address_space_of(process: &Process) {
    use crate::mem::frame::FrameState;
    use crate::mem::paging;
    // The views of an ended process went with its end (see `Process::unmap_views`); a deleted
    // threadless one's go here, each dropping its reference on its section or image segment (one
    // nothing else references goes with it, dropping its hold on its frames) once the address
    // space has let go of them. Their pages are the walk's.
    let mut from = 0;
    while let Some(view) = process.with_space(|space| space.take_view_from(from)) {
        from = view.base + 1;
        crate::ob::release_mapping(view.mapping);
    }
    // Out of the list of live directories before its frame goes: a kernel table made from here on
    // is not installed in it (it is never loaded again).
    paging::retire_address_space(process.dir_phys());
    release_process(process, paging::read_table_entries, |frame_phys| {
        // A frame goes back with its last holder: the system DLLs' pages and the shared data
        // page are the kernel's, every process one more holder of them.
        crate::mem::bootmem::with_frame_db(|db| {
            if db.unshare(frame_phys.pfn()) {
                db.release(frame_phys.pfn(), FrameState::Free);
            }
        });
    });
    // Every page has gone with the walk: the region records' pages go back to the pool.
    process.with_space(crate::mem::vm::AddressSpace::forget_regions);
}

/// The process's own reference on its object goes. The record is reused once the object is gone.
#[cfg(target_arch = "x86")]
pub(super) fn release_record(process: &Process) {
    crate::ob::release(process.object());
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;
    use crate::mem::kstacks::{GateSlots, GateStack, KernelStacks};
    use crate::mem::layout::KERNEL_STACKS;
    use crate::mem::paging::{KERNEL_HALF_START, PT_ENTRIES};
    use crate::mem::pte::PRESENT as PAGE_PRESENT;
    use crate::mem::vm::{encode, PAGE_GUARD, PAGE_NOACCESS, PAGE_READWRITE};
    use crate::process::eprocess::tests::record_at;
    use crate::sched::thread::Thread;

    // --- Teardown accounting -------------------------------------------------
    //
    // Fake physical memory: frames as pages of 1024 words, released frames collected with counts.

    struct FakeMemory {
        frames: HashMap<u32, [u32; PT_ENTRIES]>,
        released: Vec<u32>,
    }

    impl FakeMemory {
        fn new() -> Self {
            Self {
                frames: HashMap::new(),
                released: Vec::new(),
            }
        }

        /// Plant a frame whose words come from (index, value) pairs.
        fn plant(&mut self, frame: u32, words: &[(usize, u32)]) {
            let mut page = [0u32; PT_ENTRIES];
            for &(index, value) in words {
                page[index] = value;
            }
            self.frames.insert(frame, page);
        }

        fn read(&self, frame: u32, first: usize, out: &mut [u32]) {
            out.copy_from_slice(&self.frames[&frame][first..][..out.len()]);
        }

        /// Run the teardown's releases over the fake memory, in the target's order for a process
        /// nothing else holds at its reap: the reap's, then the deletion's.
        fn tear_down(&mut self, stacks: &mut KernelStacks, process: &Process) {
            self.reap(stacks);
            self.delete(process);
        }

        /// The reap's release: the parked gate stack (the system's kernel stacks give its frames
        /// back).
        fn reap(&mut self, stacks: &mut KernelStacks) {
            if let Some(parked) = stacks.take_parked() {
                self.released
                    .extend(parked.mapped().iter().map(|frame| frame.get()));
            }
        }

        /// The deletion's release: the real collection of the process's own frames, as its
        /// address space stands then.
        fn delete(&mut self, process: &Process) {
            let mut released = core::mem::take(&mut self.released);
            release_process(
                process,
                |frame, first, out| self.read(frame.get(), first, out),
                |frame_phys| released.push(frame_phys.get()),
            );
            self.released = released;
        }

        /// How many times `frame` was released.
        fn count(&self, frame: u32) -> usize {
            self.released.iter().filter(|&&f| f == frame).count()
        }
    }

    /// The main thread's gate-stack frames (slot 0) and a child's (slot 1).
    const MAIN_STACK: [u32; crate::mem::paging::GATE_STACK_PAGES] = [
        0x00F1_0000,
        0x00F2_0000,
        0x00F3_0000,
        0x00F4_0000,
        0x00F1_1000,
        0x00F2_1000,
        0x00F3_1000,
        0x00F4_1000,
    ];
    const CHILD_STACK: [u32; crate::mem::paging::GATE_STACK_PAGES] = [
        0x00F5_0000,
        0x00F6_0000,
        0x00F7_0000,
        0x00F8_0000,
        0x00F5_1000,
        0x00F6_1000,
        0x00F7_1000,
        0x00F8_1000,
    ];

    /// An ordinary gate stack at `slot` with `frames`.
    fn gate(slot: u16, frames: [u32; crate::mem::paging::GATE_STACK_PAGES]) -> GateStack {
        let mut all = [PhysAddr::ZERO; crate::mem::paging::LARGE_STACK_PAGES];
        for (slot, &frame) in all.iter_mut().zip(frames.iter()) {
            *slot = PhysAddr::new(frame);
        }
        GateStack {
            slot,
            slots: 1,
            pages: frames.len() as u8,
            frames: all,
        }
    }

    /// The kernel stack region's first table: the boot's, shared by every directory.
    const SHARED_STACK_TABLE: u32 = 0x00C0_0000;

    /// A planted directory — two user tables' worth (a TEB page and an image page), and the shared
    /// kernel half with the kernel stack region's first table — and a process whose main thread
    /// owns slot 0 and whose child owns slot 1, both attached.
    fn planted_process(
        dir: u32,
    ) -> (
        FakeMemory,
        &'static Process,
        crate::sched::testkit::Rec<Thread>,
        crate::sched::testkit::Rec<Thread>,
    ) {
        let mut mem = FakeMemory::new();
        let user_table = 0x00A0_0000;
        mem.plant(
            dir,
            &[
                (1, user_table | PAGE_PRESENT),
                // The shared kernel half: present entries that must not be walked or released.
                (
                    KERNEL_STACKS.first_entry(),
                    SHARED_STACK_TABLE | PAGE_PRESENT,
                ),
                (KERNEL_HALF_START, 0x0010_0000 | PAGE_PRESENT),
                (KERNEL_HALF_START + 1, dir | PAGE_PRESENT), // self-map
            ],
        );
        // The TEB pages (user half: the walk owns them, so the thread records must not hold them)
        // and one image page; a page the program made no-access and a guard page, both committed
        // but not present: they still name their frames.
        mem.plant(
            user_table,
            &[
                (0, 0x00E0_0000 | PAGE_PRESENT),
                (1, encode(PhysAddr::new(0x00E1_0000), PAGE_NOACCESS)),
                (
                    2,
                    encode(PhysAddr::new(0x00E2_0000), PAGE_READWRITE | PAGE_GUARD),
                ),
            ],
        );
        mem.plant(SHARED_STACK_TABLE, &[]);

        // Boxed to its final address before anything attaches to it: its threads name it by its
        // address, so the record must never move once attached.
        let process = Box::leak(Box::new(record_at(dir)));
        // The thread records are the dispatcher database's: a host dispatcher's here. The
        // system's ledger is the target's; a local one hands out the same slots here.
        crate::sched::testkit::dispatcher();
        let mut main = crate::sched::testkit::thread(process.sched_ptr());
        let mut child = crate::sched::testkit::thread(process.sched_ptr());
        let mut slots = GateSlots::empty();
        main.gate_stack = gate(slots.allocate().unwrap(), MAIN_STACK);
        child.gate_stack = gate(slots.allocate().unwrap(), CHILD_STACK);
        (mem, process, main, child)
    }

    /// Run `thread`'s exit as the exit path does, on the host dispatcher holding it: the
    /// scheduler's termination, then its own stack parked with the system's kernel stacks, the one
    /// parked before it handed back (returned, for the caller to account).
    fn exit(
        stacks: &mut KernelStacks,
        thread: crate::sched::testkit::Rec<Thread>,
    ) -> Option<GateStack> {
        let mut dispatcher = crate::sched::testkit::installed();
        dispatcher.enter(thread.id());
        dispatcher.terminate();
        stacks.park(thread.gate_stack)
    }

    /// Teardown after every thread has exited releases exactly the process's own frames, each
    /// exactly once: the last exit's parked stack, the walked user data frames (committed pages the
    /// program may not touch included) and tables, and the directory — nothing from the shared
    /// kernel half, the kernel stack region's table included. An earlier exit's stack is not
    /// teardown's: the next exit released it. A thread's TEB page is released once, by the walk
    /// (the thread records never hold user-half frames).
    #[test]
    fn teardown_releases_exactly_the_process_frames() {
        let dir = 0x0090_0000;
        let (mut mem, process, main, child) = planted_process(dir);
        let mut stacks = KernelStacks::empty();
        // The child exits first, then the main thread — whose exit hands back the child's stack
        // for release from its own.
        assert_eq!(exit(&mut stacks, child), None);
        assert_eq!(exit(&mut stacks, main), Some(gate(1, CHILD_STACK)));
        assert_eq!(process.stack_count(), 0);

        mem.tear_down(&mut stacks, process);

        let mut released = mem.released.clone();
        released.sort_unstable();
        let mut expected = vec![
            0x00A0_0000, // the user table
            0x00E0_0000, // the TEB/image data page
            0x00E1_0000, // the no-access page
            0x00E2_0000, // the guard page
            dir,         // the directory
        ];
        expected.extend_from_slice(&MAIN_STACK);
        expected.sort_unstable();
        assert_eq!(released, expected);
        // Exactly once each, always.
        for frame in expected {
            assert_eq!(mem.count(frame), 1, "frame {frame:#x}");
        }
        // The child's stack was the main thread's exit to release; the kernel half's tables and
        // targets stay.
        for frame in CHILD_STACK {
            assert_eq!(mem.count(frame), 0);
        }
        assert_eq!(mem.count(SHARED_STACK_TABLE), 0);
        assert_eq!(mem.count(0x0010_0000), 0);
        assert_eq!(stacks.take_parked(), None);
    }

    /// The teardown's order: per thread first (the parked stack), then per process (the
    /// address-space walk), the directory frame last of all.
    #[test]
    fn teardown_releases_per_thread_then_per_process() {
        let dir = 0x0090_0000;
        let (mut mem, process, main, child) = planted_process(dir);
        let mut stacks = KernelStacks::empty();
        exit(&mut stacks, child);
        exit(&mut stacks, main);

        mem.tear_down(&mut stacks, process);
        let released = &mem.released;
        assert_eq!(
            &released[..MAIN_STACK.len()],
            &MAIN_STACK,
            "the parked stack first"
        );
        assert_eq!(released.last(), Some(&dir), "the directory last");
        assert_eq!(released.len(), MAIN_STACK.len() + 4 + 1);
    }

    /// One parked stack serves the system: a process's last exit parks its stack, another
    /// process's thread exiting before the teardown releases it (handed back by its own park), and
    /// the teardown releases whatever is parked then — that other thread's stack, its owner off it
    /// for good. Every stack is released once, the process's own frames by the walk.
    #[test]
    fn a_teardown_releases_whatever_stack_is_parked() {
        let dir = 0x0090_0000;
        let (mut mem, process, main, child) = planted_process(dir);
        let mut stacks = KernelStacks::empty();
        assert_eq!(exit(&mut stacks, child), None);
        assert_eq!(exit(&mut stacks, main), Some(gate(1, CHILD_STACK)));

        // A thread of another process (slot 2) exits before the teardown runs.
        let other_process = Box::leak(Box::new(record_at(0x0095_0000)));
        let mut other = crate::sched::testkit::thread(other_process.sched_ptr());
        other.gate_stack = gate(2, [0x00D0_0000; crate::mem::paging::GATE_STACK_PAGES]);
        assert_eq!(exit(&mut stacks, other), Some(gate(0, MAIN_STACK)));

        mem.tear_down(&mut stacks, process);
        assert_eq!(mem.count(0x00D0_0000), crate::mem::paging::GATE_STACK_PAGES);
        for frame in MAIN_STACK {
            assert_eq!(mem.count(frame), 0, "released by the other thread's exit");
        }
        assert_eq!(mem.count(dir), 1);
        assert_eq!(stacks.take_parked(), None);
    }

    /// A commit into the process after its reap is released at its deletion, each frame once, the
    /// directory last: a service of another process, which found the process running, attaches
    /// and commits once the last thread has exited and the reap has run (CreateRemoteThread into
    /// an exiting child, the spawn fixture's remoteexit block: a stack's fresh table, its committed
    /// page and its guard page). The reap releases the parked gate stack alone; the deletion, held
    /// off by the service's reference on the object, walks the address space as it stands then.
    #[test]
    fn a_commit_after_the_reap_is_released_at_the_deletion() {
        let dir = 0x0090_0000;
        let (mut mem, process, main, child) = planted_process(dir);
        let mut stacks = KernelStacks::empty();
        exit(&mut stacks, child);
        exit(&mut stacks, main);
        mem.reap(&mut stacks);
        assert_eq!(
            mem.released, MAIN_STACK,
            "the reap releases the parked stack alone"
        );

        // The late commit, attached: a fresh table, the stack's top page and the guard page below.
        let late_table = 0x00A1_0000;
        let mut directory = mem.frames[&dir];
        directory[2] = late_table | PAGE_PRESENT;
        mem.frames.insert(dir, directory);
        mem.plant(
            late_table,
            &[
                (
                    PT_ENTRIES - 2,
                    encode(PhysAddr::new(0x00E5_0000), PAGE_READWRITE | PAGE_GUARD),
                ),
                (PT_ENTRIES - 1, 0x00E6_0000 | PAGE_PRESENT),
            ],
        );

        mem.delete(process);
        for frame in [
            late_table,
            0x00E5_0000,
            0x00E6_0000,
            0x00A0_0000,
            0x00E0_0000,
            0x00E1_0000,
            0x00E2_0000,
            dir,
        ] {
            assert_eq!(mem.count(frame), 1, "frame {frame:#x}");
        }
        assert_eq!(mem.released.len(), MAIN_STACK.len() + 8);
        assert_eq!(mem.released.last(), Some(&dir), "the directory last");
    }

    /// Teardown never precedes the last thread's end: a process with a thread still attached is
    /// refused.
    #[test]
    #[should_panic(expected = "teardown of a process with attached threads")]
    fn teardown_refuses_a_process_with_attached_threads() {
        let dir = 0x0090_0000;
        let (mut mem, process, _main, child) = planted_process(dir);
        let mut stacks = KernelStacks::empty();
        exit(&mut stacks, child);
        mem.tear_down(&mut stacks, process);
    }

    /// A process that never had a thread holds the stack count's sentinel, which reads as no thread
    /// attached: its teardown (its deletion's) releases its address space, the directory last.
    #[test]
    fn a_process_that_never_had_a_thread_is_torn_down() {
        let _dispatcher = crate::sched::testkit::dispatcher();
        let dir = 0x0090_0000;
        let process: &'static Process = Box::leak(Box::new(record_at(dir)));
        let mut mem = FakeMemory::new();
        let user_table = 0x00A0_0000;
        mem.plant(
            dir,
            &[
                (1, user_table | PAGE_PRESENT),
                (KERNEL_HALF_START, 0x0010_0000 | PAGE_PRESENT),
            ],
        );
        mem.plant(user_table, &[(0, 0x00E0_0000 | PAGE_PRESENT)]);
        assert_eq!(process.stack_count(), 0, "the sentinel reads as none");
        mem.tear_down(&mut KernelStacks::empty(), process);
        assert_eq!(mem.released, vec![0x00E0_0000, user_table, dir]);
    }

    /// The walk's user range ends below the kernel stack region: the region's entries are in the
    /// shared kernel half, which the walk never reaches.
    #[test]
    fn the_kernel_stack_region_sits_in_the_kernel_half() {
        assert!(KERNEL_STACKS.first_entry() >= KERNEL_HALF_START);
        assert_eq!(KERNEL_STACKS.first_entry(), 656);
        assert_eq!(KERNEL_HALF_START, 512);
    }
}
