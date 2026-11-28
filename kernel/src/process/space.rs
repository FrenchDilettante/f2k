//! A process's address space seen from outside its threads: an attach to it, and the unmapping
//! of its views at its end.

use super::Process;

impl Process {
    /// Attach the running thread to this process's address space until the guard drops (see
    /// [`crate::sched::attach`]): its user pages are the live ones, while the thread's own process
    /// stays the calling process ([`super::current`]). The record outlives the scope: the caller
    /// holds a reference on the process, or builds it.
    pub fn attach(&self) -> crate::sched::attach::Attached {
        // SAFETY: the scheduling record is pinned with this process record; the caller holds a
        // reference on the process, or builds it, so it outlives the scope.
        unsafe { crate::sched::attach::attach(self.sched_ptr()) }
    }

    /// Unmap every view of the process's address space, the live one: a write view's written pages
    /// go back to its file, its pages go, and the reference each held on its section or segment
    /// is dropped (one nothing else references goes with it, a segment closing its file). Windows
    /// 2000's MmCleanProcessAddressSpace: the process's end runs it before its object signals, so
    /// a waiter finds the files its views mapped written and closed. The rest of the address
    /// space goes at the teardown.
    pub fn unmap_views(&self) {
        use crate::mem::vm::CurrentPages;
        // One view a hold of the space, lowest first; its write-back and its reference outside it.
        let mut from = 0;
        while let Some((view, region)) = self.with_space(|space| {
            let view = space.take_view_from(from)?;
            Some((view, space.region_at(view.base)))
        }) {
            from = view.base + 1;
            let _ = region.map(|region| crate::nt::section::write_back_view(&view, &region));
            self.with_space(|space| space.release(&mut CurrentPages, view.base).ok());
            crate::ob::release_mapping(view.mapping);
        }
    }
}
