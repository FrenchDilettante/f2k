//! The process's handle table: a handle's insert, close and inheritance, and the exit's release
//! of every handle.

#[cfg(target_arch = "x86")]
use super::threads;
use super::Process;
use crate::sched::object::{HandleTable, FIRST_HANDLE_INDEX, HANDLE_SHIFT};

/// How many handle-table slots one hold of a table reaches where a walk of the whole table
/// releases the lock between its steps (the exit's closing of every handle, an inheritance): few
/// enough for a step's copy of them to sit on a kernel stack.
const HANDLE_STEP: usize = 32;

impl Process {
    /// Close a handle: the table's claim ends — the object's handle, with its reference (the last
    /// handle cleans a file object up, the last reference deletes the object). False when the
    /// handle names nothing.
    pub fn close_handle(&self, handle: u32) -> bool {
        let Some(entry) = self.take_handle(handle) else {
            return false;
        };
        self.release_handle(entry);
        true
    }

    /// The first half of a handle's close: its slot is free from here on (the next insert takes
    /// it), while what its entry names stays counted until [`Process::release_handle`]. None when
    /// the handle names nothing.
    pub fn take_handle(&self, handle: u32) -> Option<crate::ob::Entry> {
        self.with_handles(|table| table.close(handle))
    }

    /// The second half of a handle's close: what the entry [`Process::take_handle`] took out
    /// names is released (see [`Process::close_handle`]), the table's lock released by then.
    pub fn release_handle(&self, entry: crate::ob::Entry) {
        self.release_entry(entry);
    }

    /// Change the entry a handle names in this process's table with `change` (its inheritance, its
    /// protection from close: NtSetInformationObject's); false when the handle names nothing.
    pub fn update_handle(
        &self,
        handle: u32,
        change: impl FnOnce(crate::ob::Entry) -> crate::ob::Entry,
    ) -> bool {
        self.with_handles(|table| table.update(handle, change))
    }

    /// Release what one closed handle named. A process's last reference beside its own going
    /// deletes the process if it never had a thread or has been reaped (see
    /// `threads::delete_if_abandoned`).
    fn release_entry(&self, entry: crate::ob::Entry) {
        match entry.target {
            #[cfg(target_arch = "x86")]
            crate::ob::Target::Object(id) => {
                // What the close leaves (a file object's cleanup, which may reach the disk) is
                // finished once the directory is released.
                crate::ob::locked(|directory| directory.handle_closed(id)).finish();
                if id.kind == crate::ob::ObjectType::Process {
                    threads::delete_if_abandoned(id);
                }
            }
            #[cfg(not(target_arch = "x86"))]
            crate::ob::Target::Object(_) => {}
        }
    }

    /// Insert a handle to object `id` with `access` and `inheritance`, the object counting it; none
    /// when the table is full or the object is gone (the object is left as it was). The slot is
    /// reserved in one hold of the table, the object counted in a hold of the directory after it,
    /// and the entry fills the slot in a last hold of the table (see
    /// [`Process::fill_reserved`]): another thread's insert in between cannot take the slot. The
    /// caller writes the handle to user memory once all are released (Windows 2000's
    /// ObInsertObject shape), and closes it again if that write faults.
    #[cfg(target_arch = "x86")]
    pub fn insert_object(
        &self,
        id: crate::ob::ObjectId,
        access: u32,
        inherit: bool,
    ) -> Option<core::num::NonZeroU32> {
        let handle = self.reserve_handle()?;
        if self.fill_reserved(handle, id, access, inherit) {
            Some(handle)
        } else {
            self.unreserve_handle(handle);
            None
        }
    }

    /// Reserve a slot of the handle table for a handle to come (see
    /// [`crate::sched::object::HandleTable::reserve`]); none when no slot is to be had. The
    /// reserving call fills it ([`Process::fill_reserved`]) or drops it
    /// ([`Process::unreserve_handle`]).
    pub fn reserve_handle(&self) -> Option<core::num::NonZeroU32> {
        core::num::NonZeroU32::new(self.with_handles(|table| table.reserve()))
    }

    /// Drop a reservation [`Process::reserve_handle`] made: the slot is free again.
    pub fn unreserve_handle(&self, handle: core::num::NonZeroU32) {
        self.with_handles(|table| table.unreserve(handle.get()));
    }

    /// Fill the slot `handle` reserved with a handle to object `id` with `access` and
    /// `inheritance`, the object counting it: false when the object is gone or the table was
    /// emptied since (the process's exit closed every handle; the object's count is taken back).
    /// The caller drops the reservation on a false (a drop of one the table no longer holds is
    /// nothing).
    #[cfg(target_arch = "x86")]
    pub fn fill_reserved(
        &self,
        handle: core::num::NonZeroU32,
        id: crate::ob::ObjectId,
        access: u32,
        inherit: bool,
    ) -> bool {
        if !crate::ob::locked(|directory| directory.handle_opened(id)) {
            return false;
        }
        let entry = crate::ob::Entry::object(id, access, inherit);
        if self.with_handles(|table| table.fill(handle.get(), entry)) {
            return true;
        }
        crate::ob::locked(|directory| directory.handle_closed(id)).finish();
        false
    }

    /// Take into this process's table, a fresh one, every inheritable handle of `parent`'s, each at
    /// its own value with its access and inheritance — the documented inheritance of a process
    /// created with InheritObjectTable (CreateProcess's bInheritHandles) — each object counting its
    /// new handle. (The console handles are not the table's: NtCreateProcess hands every child the
    /// parent's inheritable ones.) Returns how many handles were taken. The tables are walked a
    /// step of [`HANDLE_STEP`] slots at a time, up to the parent's highest slot, each lock held for
    /// its own part of the step: the parent's entries read, the directory counting the ones taken,
    /// the child's slots taking them (its table growing to them).
    ///
    /// STATUS_INSUFFICIENT_RESOURCES when no page is left for a slot (Windows 2000's answer when
    /// the handle table's duplication fails): the handles from there on are not taken, their
    /// counts given back, and the caller deletes the child, which closes those taken.
    #[cfg(target_arch = "x86")]
    pub fn inherit_handles(&self, parent: &Process) -> Result<usize, crate::status::NtStatus> {
        let mut taken = 0;
        let mut refused = false;
        let mut first = FIRST_HANDLE_INDEX;
        loop {
            let mut step = [None; HANDLE_STEP];
            let end = parent.with_handles(|table| {
                for (entry, index) in step.iter_mut().zip(first..) {
                    *entry = table
                        .lookup(index << HANDLE_SHIFT)
                        .filter(|entry| entry.inherit);
                }
                table.high_water()
            });
            // A handle names a live object (it holds it), so the count always takes.
            crate::ob::locked(|directory| {
                for entry in step.iter_mut() {
                    let counted = entry
                        .and_then(|entry| entry.object_id())
                        .is_some_and(|id| directory.handle_opened(id));
                    if !counted {
                        *entry = None;
                    }
                }
            });
            self.with_handles(|table| {
                for (entry, index) in step.iter_mut().zip(first..) {
                    if let Some(taking) = *entry {
                        refused = refused || !table.inherit_entry(index, taking);
                        if !refused {
                            *entry = None;
                            taken += 1;
                        }
                    }
                }
            });
            // What found no slot: its count given back.
            for entry in step.into_iter().flatten() {
                self.release_entry(entry);
            }
            first += HANDLE_STEP as u32;
            if refused || first >= end {
                break;
            }
        }
        self.with_handles(HandleTable::end_inheritance);
        if refused {
            Err(crate::status::STATUS_INSUFFICIENT_RESOURCES)
        } else {
            Ok(taken)
        }
    }

    /// Release every handle at once: the process-exit step. Each closes as a CloseHandle would, in
    /// slot order: a step of [`HANDLE_STEP`] slots is taken out of the table in one hold, and what
    /// they named released after it, up to the table's highest slot. The emptied table gives its
    /// pages back.
    pub fn release_handles(&self) {
        let mut first = FIRST_HANDLE_INDEX;
        loop {
            let mut step = [None; HANDLE_STEP];
            let end = self.with_handles(|table| {
                for (entry, index) in step.iter_mut().zip(first..) {
                    *entry = table.close(index << HANDLE_SHIFT);
                }
                table.high_water()
            });
            for entry in step.into_iter().flatten() {
                self.release_entry(entry);
            }
            first += HANDLE_STEP as u32;
            if first >= end {
                break;
            }
        }
        self.with_handles(|table| table.drain(|_| {}));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::process::eprocess::tests::fresh_process;

    /// The parts are locked apart: the handle table and the address space each by its own lock,
    /// one hold after the other.
    #[test]
    fn the_parts_lock_apart() {
        let process = fresh_process();
        let handle = process.with_handles(|table| table.insert(event_entry()));
        assert!(process.with_space(|space| space.region_at(0x0040_0000).is_none()));
        assert_eq!(process.lookup_handle(handle), Some(event_entry()));
    }

    /// A handle-table entry naming an event (the host has no object manager to count it).
    fn event_entry() -> crate::ob::Entry {
        crate::ob::Entry::object(
            crate::ob::ObjectId {
                kind: crate::ob::ObjectType::Event,
                index: 0,
                generation: 0,
            },
            crate::ob::EVENT_ALL_ACCESS,
            false,
        )
    }

    /// A handle table growing from `pages` pages only: past them it refuses as when the nonpaged
    /// pool is spent.
    fn budgeted_handles(process: &Process, pages: usize) -> &'static crate::slots::HostPages {
        let pages = Box::leak(Box::new(crate::slots::HostPages::with_budget(pages)));
        process.with_handles(|table| {
            table.reset();
            *table = HandleTable::on(pages);
        });
        pages
    }

    /// A create's slot is its own from its reservation on: with the table one slot from full (its
    /// one page's slots taken but one, and no page left), an insert between the reservation and
    /// the fill finds the table full (and fails, as a table full does) rather than taking the slot
    /// the create counted on, whose caller then panicked on a null handle. A dropped reservation
    /// frees its slot.
    #[test]
    fn a_reserved_handle_survives_a_racing_insert() {
        let process = fresh_process();
        budgeted_handles(&process, 1);
        process.with_handles(|table| {
            // Slot 0 is never handed out; the page's last slot is the reservation's.
            for _ in 1..crate::sched::object::SLOTS_PER_PAGE - 1 {
                assert_ne!(table.insert(event_entry()), 0);
            }
        });
        let reserved = process.reserve_handle().expect("the last slot");
        assert!(process.handles_full());
        assert_eq!(process.with_handles(|table| table.insert(event_entry())), 0);
        assert_eq!(process.reserve_handle(), None);
        assert!(process.with_handles(|table| table.fill(reserved.get(), event_entry())));
        assert_eq!(process.lookup_handle(reserved.get()), Some(event_entry()));
        assert!(process.close_handle(reserved.get()));
        let again = process.reserve_handle().expect("the slot closed");
        process.unreserve_handle(again);
        assert!(!process.handles_full());
    }

    /// The process-exit step closes every handle at once (an open file's among them: a file object
    /// is an object like any other, its cleanup the object manager's), and the table starts over.
    #[test]
    fn the_exit_step_releases_every_handle() {
        let process = fresh_process();
        let pages = budgeted_handles(&process, usize::MAX);
        let handle = process.with_handles(|table| table.insert(event_entry()));
        process.with_handles(|table| {
            // Past the first step of the walk, and past the old fixed table's 1,024 slots.
            for _ in 0..1_100 {
                table.insert(event_entry());
            }
        });
        let last = process.with_handles(|table| table.high_water() - 1) << HANDLE_SHIFT;
        assert!(process.lookup_handle(last).is_some());
        assert!(pages.held() > 1, "the table grew");
        process.release_handles();
        assert_eq!(pages.held(), 0, "the emptied table's pages given back");
        assert!(process.lookup_handle(last).is_none());
        assert_eq!(process.with_handles(|table| table.live()), 0);
        assert!(process.lookup_handle(handle).is_none());
        assert!(!process.close_handle(handle), "closed already");
        assert_eq!(
            process.with_handles(|table| table.insert(event_entry())),
            4,
            "the table starts over"
        );
    }
}
