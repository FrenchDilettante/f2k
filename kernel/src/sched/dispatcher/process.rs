//! A thread's process: joining its owner's thread list, the address-space attach
//! (KeStackAttachProcess's bookkeeping), and the walks of a process's threads.

use super::Dispatcher;
use crate::sched::list;
use crate::sched::process::{ProcessRef, ProcessThreads, SchedProcess};
use crate::sched::thread::{Thread, ThreadId};

impl Dispatcher {
    /// Attach `thread` (a renewed record) to `process`: take the process's base priority, quantum
    /// and boost policy, join its thread list, and account the kernel stack. After this the thread
    /// is Initialized and schedulable.
    ///
    /// # Safety
    ///
    /// `process` is a live record at its final address, reached by nothing else meanwhile, and
    /// outlives the thread's membership in its list.
    pub unsafe fn attach(&mut self, thread: ThreadId, process: *mut SchedProcess) {
        let record = self.thread_mut(thread);
        // Every thread is attached at its final address before it first runs: the place the
        // switch saves its floating-point state to.
        assert!(
            (core::ptr::addr_of!(record.fpu) as usize)
                .is_multiple_of(crate::sched::thread::FPU_STATE_ALIGN),
            "a thread's floating-point area is 16-byte aligned"
        );
        // SAFETY: the caller's contract: the record is live, and nothing else reaches it.
        unsafe { record.take_process_data(process) };
        // SAFETY: as above; the thread keeps `process` itself, so this borrow (and the list's,
        // below) leave its pointer valid.
        let owner = unsafe { &mut *process };
        if owner.stack_count == crate::sched::process::NO_THREADS {
            owner.stack_count = 1;
        } else {
            owner.stack_count += 1;
        }
        owner.thread_seed = owner.thread_seed.wrapping_add(1);
        list::push_back(self, ProcessThreads(ProcessRef::of(process)), thread);
    }

    /// The owning process of `thread`, to change, for as long as this borrow of the dispatcher.
    pub(super) fn owner_mut(&mut self, thread: ThreadId) -> &mut SchedProcess {
        let process = ProcessRef::of(self.thread(thread).process);
        // SAFETY: the reference lives as long as this exclusive borrow of the dispatcher, which
        // serializes every use of the attached thread's process record.
        unsafe { process.get_mut() }
    }

    /// Begin running `thread` on `target`'s address space (see [`crate::sched::attach`]): the
    /// thread's bookkeeping, and the target's count of threads attached to it. Returns the
    /// directory to load, or none when `target` is the thread's address space already (a scope that
    /// changes nothing).
    ///
    /// # Panics
    ///
    /// The thread is attached to another process already: attaches do not nest.
    ///
    /// # Safety
    ///
    /// `target` is a live process record that outlives the scope.
    pub(crate) unsafe fn attach_space(
        &mut self,
        thread: ThreadId,
        target: *mut SchedProcess,
    ) -> Option<crate::mem::phys::PhysAddr> {
        let process = ProcessRef::of(target);
        // SAFETY: the target outlives the scope (the caller's contract), and this exclusive
        // borrow of the dispatcher serializes every use of it; the thread record is another
        // record than the process's.
        let dir_phys = unsafe { self.thread_mut(thread).attach_space(target) }?;
        // SAFETY: as above.
        let target = unsafe { process.get_mut() };
        target.attach_count += 1;
        Some(dir_phys)
    }

    /// Return `thread` to its own address space, from the one it attached to: the thread's
    /// bookkeeping, and the count of threads attached to that one. Kernel APCs the scope held off
    /// have their delivery armed again, for the thread's next window (Windows 2000's
    /// KeUnstackDetachProcess requests the APC interrupt for them). Returns the owner's directory,
    /// to load, and whether that was the last thread attached to the process.
    ///
    /// # Panics
    ///
    /// The thread is not attached.
    pub(crate) fn detach_space(&mut self, thread: ThreadId) -> (crate::mem::phys::PhysAddr, bool) {
        let space = ProcessRef::of(self.thread(thread).space.cast_mut());
        let record = self.thread_mut(thread);
        let dir_phys = record.detach_space();
        if !record.kernel_apcs.is_empty() {
            record.kernel_apc_pending = true;
        }
        // SAFETY: the process attached to outlives the scope, which ends here, and this exclusive
        // borrow of the dispatcher serializes every use of it.
        let space = unsafe { space.get_mut() };
        space.attach_count -= 1;
        (dir_phys, space.attach_count == 0)
    }

    /// The first attached thread of `process` other than `except` that is not terminating already,
    /// in creation order, or none. A process-ending termination repeats this query, one termination
    /// per answer: each marks its thread terminating (it stays attached until its own exit), so the
    /// walk never holds a link across a change and never answers the same thread twice.
    pub fn first_thread_except(
        &self,
        process: *mut SchedProcess,
        except: Option<ThreadId>,
    ) -> Option<ThreadId> {
        list::iter(self, ProcessThreads(ProcessRef::of(process)))
            .find(|&thread| Some(thread) != except && !self.thread(thread).terminate_pending)
    }

    /// Whether any attached thread of `process` satisfies `test`.
    pub fn any_thread_of(
        &self,
        process: *mut SchedProcess,
        test: impl Fn(&Thread) -> bool,
    ) -> bool {
        list::iter(self, ProcessThreads(ProcessRef::of(process)))
            .any(|thread| test(self.thread(thread)))
    }
}
