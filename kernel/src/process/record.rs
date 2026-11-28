//! A process record written in place, at its final address in the process pool's side table.

use super::eprocess::{Process, ProcessState};
use super::identity::{Identity, IdentityCell};
use crate::mem::phys::PhysAddr;
use crate::mem::vm::AddressSpace;
use crate::mem::ws::WorkingSet;
use crate::sched::object::HandleTable;
use crate::sched::process::PinnedProcess;
use crate::sync::field::field_ptr;
use crate::sync::ShortLock;

// SAFETY: `write_fresh` writes every field of the record.
unsafe impl crate::slots::Record for Process {
    /// Write a record no process holds at `record`, part by part: the in-place form of
    /// [`Process::empty`], for a record made at its final address in the process pool's side
    /// table (by value it would pass through the caller's stack, which is smaller than it). The
    /// address space and the working set are built in place at their locks' first acquisitions;
    /// the handle table holds no page until its first insert, so it is small enough to write.
    unsafe fn write_fresh(record: *mut Process, _: u32) {
        let sched = PinnedProcess::new(PhysAddr::ZERO, crate::sched::NORMAL_BASE);
        // SAFETY: (each write) the caller's contract (`record` is valid for writes and aligned);
        // every field is written at its offset in the record, the two large ones in place.
        unsafe { field_ptr!(record, Process, sched).write(sched) };
        // SAFETY: as above.
        unsafe { field_ptr!(record, Process, identity).write(IdentityCell::new(Identity::NONE)) };
        // SAFETY: as above.
        unsafe { field_ptr!(record, Process, state).write(ShortLock::new(ProcessState::fresh())) };
        // SAFETY: as above.
        unsafe { field_ptr!(record, Process, handles).write(ShortLock::new(HandleTable::new())) };
        let space = field_ptr!(record, Process, space);
        // SAFETY: as above; `write_empty` writes a whole address space at the address it is given.
        unsafe { ShortLock::write_in_place(space, AddressSpace::write_empty) };
        let working_set = field_ptr!(record, Process, working_set);
        // SAFETY: as above; `write_empty` writes a whole working set at the address it is given.
        unsafe { ShortLock::write_in_place(working_set, WorkingSet::write_empty) };
    }
}
