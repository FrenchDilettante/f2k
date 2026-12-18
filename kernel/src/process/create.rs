//! A process's creation (PspCreateProcess): its record taken from the pool over a fresh address
//! space, a boot's program's main thread, and the queries over its threads.

use super::delete::release_record;
use super::eprocess::{locked, ProcessState};
use super::identity::Identity;
use super::{cid, foreground, ordinals, pool, Process, ProcessName, NORMAL_PRIORITY_CLASS};
use crate::mem::paging;
use crate::mem::phys::PhysAddr;
use crate::mem::vm::AddressSpace;
use crate::mem::ws::WorkingSet;
use crate::sched::process::SchedProcess;

impl Process {
    /// Take this record, whose process object `object` the directory has just made (so nothing
    /// names it yet), for a new process: named `name`, its client id `id` (reserved for it, see
    /// [`cid`]), created by the process whose client id is `parent_id` (zero: none), running as leg
    /// `leg` (none for a child), over the address space at `dir_phys`. Every part starts over in
    /// place: its previous process (if any) was torn down before its object went.
    #[cfg(target_arch = "x86")]
    pub(super) fn renew(
        &self,
        object: crate::ob::ObjectId,
        id: u32,
        dir_phys: PhysAddr,
        name: ProcessName,
        leg: Option<u32>,
        parent_id: u32,
    ) {
        let identity = Identity {
            name,
            id,
            serial: NEXT_SERIAL.fetch_add(1, core::sync::atomic::Ordering::Relaxed),
            created: crate::time::system_filetime(),
            parent_id,
            leg,
            object,
            dir_phys,
        };
        // The record is taken for a new process whose object the directory has just made: nothing
        // names it yet, so nothing else writes its identity.
        self.identity.renew(identity);
        crate::level::raised::<crate::level::Dispatch, _>(|dispatch| {
            let mut dispatcher = crate::sched::DISPATCHER.get(dispatch);
            let sched = self.sched.get_mut(&mut dispatcher);
            assert!(
                sched.has_no_threads() && sched.attach_count() == 0,
                "a free process record has no thread"
            );
            *sched = SchedProcess::pooled(dir_phys, crate::sched::NORMAL_BASE, object.index);
            // A new process starts in the background (PspForegroundQuantum[0]); the next settle
            // point moves it to the foreground when it belongs there.
            sched.set_thread_quantum(foreground::thread_quantum(false, NORMAL_PRIORITY_CLASS));
        });
        foreground::console_changed();
        self.with_handles(|table| {
            table.drain(|_| unreachable!("a free process record holds no handle"))
        });
        // The address space's reset starts the commit quota over at the system's commit limit too.
        self.with_space(AddressSpace::reset);
        // The working set starts over too, at the default limits.
        self.with_working_set(WorkingSet::reset);
        locked(&self.state, |state| {
            *state = ProcessState::fresh();
            state.process_group = identity.id;
        });
    }

    /// Create a process with no thread: a fresh address space with the record taken from the
    /// pool, named `name`, created by the process whose client id is `parent_id` (zero: none),
    /// running as leg `leg` (none for a child). The address space is not live: the caller attaches
    /// to the process ([`Process::attach`]) to map its user pages, each inside one of its regions.
    ///
    /// STATUS_INSUFFICIENT_RESOURCES when no process record is to be had (Windows 2000's answer to
    /// a full table); the fresh directory is given back then.
    pub fn create(
        name: ProcessName,
        leg: Option<u32>,
        parent_id: u32,
    ) -> Result<&'static Process, crate::status::NtStatus> {
        let dir_phys = paging::create_address_space();
        let process = match pool::create(dir_phys, name, leg, parent_id) {
            Ok(process) => process,
            Err(status) => {
                free_directory(dir_phys);
                return Err(status);
            }
        };
        Ok(process)
    }

    /// Create a boot's program's process (see [`Process::create`]), then its main thread taking
    /// the system's lowest free gate-stack slot, the fixed TEB page, and the process's scheduling
    /// data. `leg` is the boot's program the process runs as. Returns the record for the caller's
    /// setup (the loader's), which threads it through.
    ///
    /// STATUS_INSUFFICIENT_RESOURCES when a process record, a gate-stack slot or a thread record is
    /// not to be had (Windows 2000's answer to a full table or an exhausted kernel stack). A
    /// refusal leaves nothing behind: what was taken before it — the address space, the process
    /// object and its record, the slot — is given back, in the reverse order.
    pub fn start(
        name: ProcessName,
        leg: Option<u32>,
    ) -> Result<&'static Process, crate::status::NtStatus> {
        use crate::status::STATUS_INSUFFICIENT_RESOURCES;
        let process = Process::create(name, leg, 0)?;

        // The main thread's gate stack, taken before its record (as a created thread's is): a
        // release undoes it when the record is not to be had, and nothing is attached before both
        // are held.
        let Some(stack) = crate::mem::kstacks::create() else {
            process.abandon();
            return Err(STATUS_INSUFFICIENT_RESOURCES);
        };
        // Its client id, reserved before its record too: it names the thread once the record is.
        let Some(thread_id) = cid::reserve() else {
            crate::mem::kstacks::release(stack);
            process.abandon();
            return Err(STATUS_INSUFFICIENT_RESOURCES);
        };

        // The main thread: its object holds the thread's own reference while it runs (released at
        // its end), on any free record of the pool; it holds the process's ordinal 0 (the fixed
        // TEB page), its stack a system region rather than a reservation of its own. It attaches
        // to the process and runs on the gate stack just taken.
        let made = crate::ob::locked(|directory| {
            let id = directory.create_thread()?;
            directory
                .ordinals(process.object())
                .expect("a process being started has its object")
                .hold_main(id, 0);
            Some((id, directory.renew_thread(id)))
        });
        let Some((object, thread)) = made else {
            cid::unreserve(thread_id);
            crate::mem::kstacks::release(stack);
            process.abandon();
            return Err(STATUS_INSUFFICIENT_RESOURCES);
        };
        let created = crate::time::system_filetime();
        crate::level::raised::<crate::level::Dispatch, _>(|dispatch| {
            let mut dispatcher = crate::sched::DISPATCHER.get(dispatch);
            let record = dispatcher.thread_mut(thread);
            record.gate_stack = stack;
            record.initial_stack = stack.top();
            record.ordinal = ordinals::MAIN;
            record.teb_va = crate::user::TEB_PAGE;
            record.thread_id = thread_id;
            record.create_time = created;
            // SAFETY: the scheduling record is the pool's, at its final address, reached only
            // through this borrow of the dispatcher meanwhile, and it outlives its threads (its
            // teardown follows the last one's end).
            unsafe { dispatcher.attach(thread, process.sched_ptr()) };
        });
        cid::fill(thread_id, cid::Named::Object(object));
        // The TSS `esp0` is the switch's to install: the first switch into the main thread loads
        // its stack top.
        Ok(process)
    }

    /// Undo a start refused before the main thread was attached: the process's own reference on
    /// its object goes (no handle exists yet, so the object and the record go with it), then the
    /// fresh address space's directory, which maps nothing yet.
    fn abandon(&self) {
        let dir_phys = self.dir_phys();
        self.give_back_id();
        release_record(self);
        free_directory(dir_phys);
    }

    /// Whether the process has a main thread: a boot's program from its start, a process another
    /// created (NtCreateProcess) from its first thread's creation on.
    pub fn has_main_thread(&self) -> bool {
        crate::ob::locked(|directory| {
            directory
                .ordinals(self.object())
                .is_some_and(|ordinals| ordinals.has_main())
        })
    }

    /// The process's main thread's record, while its object lives; none before the process has
    /// one, and once the object is gone (the record may be another thread's by then).
    pub fn main_thread(&self) -> Option<crate::sched::thread::ThreadId> {
        crate::ob::locked(|directory| {
            let id = directory.ordinals(self.object())?.main()?;
            directory.thread(id)
        })
    }

    /// The TEB of every thread of this process that has one: the main thread's, then the created
    /// threads' (terminated ones too: their pages stay mapped until the ordinal is vacated), in
    /// ordinal order, each found in a hold of the directory of its own. Another process's threads
    /// are never among them.
    pub fn thread_tebs(&self) -> impl Iterator<Item = u32> + '_ {
        let mut from = 0;
        core::iter::from_fn(move || {
            let (ordinal, teb) = crate::ob::locked(|directory| {
                directory
                    .ordinals(self.object())?
                    .tebs()
                    .find(|&(ordinal, _)| ordinal >= from)
            })?;
            from = ordinal + 1;
            Some(teb)
        })
    }
}

/// The next process's place in the order of creation (see [`Identity`]'s `serial`). A u32 wraps
/// only after four billion creations, far past what a boot runs.
#[cfg(target_arch = "x86")]
static NEXT_SERIAL: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

/// Give back the directory frame of an address space that maps nothing of its own (a start
/// refused before its first mapping): its kernel half is shared, so the frame is all it holds.
#[cfg(target_arch = "x86")]
fn free_directory(dir_phys: PhysAddr) {
    use crate::mem::frame::FrameState;
    crate::mem::paging::retire_address_space(dir_phys);
    crate::mem::bootmem::with_frame_db(|db| db.release(dir_phys.pfn(), FrameState::Free));
}
