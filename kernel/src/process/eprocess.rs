// Not yet wired into a caller; consumed as the slices land.
#![allow(dead_code)]
//! The process record (Windows 2000's EPROCESS): its parts, each behind what guards it, what is
//! read from them, and the end state its threads decide.

use super::identity::{Identity, IdentityCell};
use super::{exit, foreground, ProcessName};
use crate::mem::phys::PhysAddr;
use crate::mem::vm::AddressSpace;
use crate::mem::ws::WorkingSet;
use crate::sched::object::HandleTable;
use crate::sched::process::{PinnedProcess, SchedProcess};
use crate::sync::ShortLock;

/// A process: one address space and its threads (Windows 2000's EPROCESS, the process object's
/// body: the record shares its object's index). Its parts are reached apart, each the way its
/// users need it, so no part is ever borrowed for another's sake:
///
/// - the scheduling record (KPROCESS) is the dispatcher's, at the dispatch level;
/// - the identity is written when the process is created, before anything can name it, and read
///   freely after, each copy whole under the process lock (a spin lock, see [`IdentityCell`]);
/// - the handle table, the address space and the rest of what changes are each behind a short lock
///   of their own (Windows 2000's handle-table lock, the address-space locks, the process lock),
///   held only for the change itself: never across a wait, a hold of the directory or a copy of
///   user memory. The page-fault path takes the address space's alone.
pub struct Process {
    /// The scheduling record: the dispatcher's, which the process's threads link to (their owner
    /// and address-space pointers), and the switch reads the directory base from.
    pub(super) sched: PinnedProcess,
    /// Who the process is (see [`IdentityCell`]).
    pub(super) identity: IdentityCell,
    /// The handle table: the process's handles-to-objects (its open files' among them: a file
    /// object each, see `crate::fs::file`).
    pub(super) handles: ShortLock<HandleTable>,
    /// The address space's regions and views, and its commit quota: every user page the process
    /// holds lies in one, and every mapping, commit and release goes through it.
    pub(super) space: ShortLock<AddressSpace>,
    /// The process's working set: the resident user pages of its address space, in
    /// least-recently-used order (see [`crate::mem::ws`]), which the trim policy
    /// ([`crate::mem::wstrim`]) trims under free-frame pressure.
    pub(super) working_set: ShortLock<WorkingSet>,
    /// What else changes over the process's life (see [`ProcessState`]).
    pub(super) state: ShortLock<ProcessState>,
}

/// What changes in a process besides its handles and its address space, behind one short lock:
/// small values read and written in place, the end state among them.
pub(super) struct ProcessState {
    /// The priority class (PROCESS_PRIORITY_CLASS_*, ProcessPriorityClass's value).
    pub(super) priority_class: u8,
    /// Whether the process is in the foreground (Windows 2000 keeps it as the process's memory
    /// priority, MEMORY_PRIORITY_FOREGROUND): its threads' quantum is stretched (see
    /// [`foreground`]).
    pub(super) foreground: bool,
    /// The hard-error mode (DefaultHardErrorProcessing, ProcessDefaultHardErrorMode's value: the
    /// hard-error and fault dialogs it governs never exist here; the value is kept for its round
    /// trip).
    pub(super) hard_error_mode: u32,
    /// The process's console handles: the console server's own, outside the handle table, as
    /// Windows 2000's csrss keeps them (see `crate::csr`).
    pub(super) console: rtl::console::Handles,
    /// The process group the process belongs to, named by its leader's client id (Windows 2000's
    /// CSR_PROCESS.ProcessGroupId): the console's control events go to a group. A process leads a
    /// group of its own until its creator says otherwise (see [`Process::set_process_group`]).
    pub(super) process_group: u32,
    /// The process's connection to win32k: its window station's and desktop's handles, made at its
    /// first win32k service (see `crate::win32k::winsta`); none until then.
    pub(super) win32k: Option<crate::win32k::winsta::Connection>,
    /// Why the process ended, recorded by its last thread's exit; the idle thread's reap step
    /// tears down a process once this is set.
    pub(super) end: Option<exit::ProcessEnd>,
    /// The end NtTerminateProcess or a fault decided for the process, while other threads were
    /// still to take their exit APCs: the last thread to exit ends the process with it.
    pub(super) handed_end: Option<exit::ProcessEnd>,
    /// Whether another process terminated it while it had no thread (see
    /// `threads::terminate_process`): it takes no new thread, and is not terminated twice. Nothing
    /// ends it: it goes with its object's last reference.
    pub(super) ending: bool,
    /// Whether the process's deletion has begun (see [`Process::delete`]): it runs once.
    pub(super) deleting: bool,
    /// Whether the teardown has run: the reap's, or a deletion's. A reaped process is deleted
    /// with its object's last reference beside its own.
    pub(super) torn_down: bool,
    /// The subsystem registration the process made (see [`super::subsys`]), kept for the process's
    /// life so the reap path can stop the machine when a subsystem ends; none when it registered
    /// none.
    pub(super) subsystem: Option<super::subsys::Registration>,
}

impl ProcessState {
    /// A new process's state: the default class and mode, the standard console handles, nothing
    /// ended.
    pub(super) const fn fresh() -> Self {
        ProcessState {
            priority_class: NORMAL_PRIORITY_CLASS,
            foreground: false,
            hard_error_mode: DEFAULT_HARD_ERROR_MODE,
            console: rtl::console::Handles::standard(),
            process_group: 0,
            win32k: None,
            end: None,
            handed_end: None,
            ending: false,
            deleting: false,
            torn_down: false,
            subsystem: None,
        }
    }
}

/// The default priority class: PROCESS_PRIORITY_CLASS_NORMAL.
pub const NORMAL_PRIORITY_CLASS: u8 = crate::nt::process::PRIORITY_CLASS_NORMAL;
/// The default hard-error mode: 1, hard errors reported (a process created without
/// CREATE_DEFAULT_ERROR_MODE's parent mode; kernel32's SetErrorMode reads it as mode 0).
pub const DEFAULT_HARD_ERROR_MODE: u32 = 1;

/// Run `f` on `lock`'s value, locked: the bridge for the process's parts, whose users hold no
/// passive token, which it makes for the hold (as [`crate::ob::locked`] does for the directory).
///
/// # Panics
///
/// The processor is above the passive level: inside a process's lock or the directory's already
/// (`f`, or what it calls, taking one again), or at a raised level, where nothing may wait for it.
pub(super) fn locked<T, R>(lock: &ShortLock<T>, f: impl FnOnce(&mut T) -> R) -> R {
    assert_eq!(
        crate::pcr::pcr().current(),
        crate::interrupt::irql::PASSIVE,
        "a process's lock taken above the passive level"
    );
    // SAFETY: a passive entry (see `At::enter`): the ledger reads the passive level, and the token
    // stays on this thread, dropped with this frame.
    let mut passive = unsafe { crate::level::At::<crate::level::Passive>::enter() };
    let mut guard = lock.lock(&mut passive);
    f(&mut guard)
}

impl Process {
    /// A record no process holds: every pool record's at the kernel's build.
    pub const fn empty() -> Self {
        Process {
            sched: PinnedProcess::new(PhysAddr::ZERO, crate::sched::NORMAL_BASE),
            identity: IdentityCell::new(Identity::NONE),
            handles: ShortLock::new(HandleTable::new()),
            space: ShortLock::new(AddressSpace::new()),
            working_set: ShortLock::new(WorkingSet::with_default_limits()),
            state: ShortLock::new(ProcessState::fresh()),
        }
    }

    /// The process's name.
    pub fn name(&self) -> ProcessName {
        self.identity.get().name
    }

    /// The process's client id.
    pub fn id(&self) -> u32 {
        self.identity.get().id
    }

    /// The process's place in the order of creation (see [`Identity`]'s `serial`).
    pub fn serial(&self) -> u32 {
        self.identity.get().serial
    }

    /// The process's creation time, a FILETIME (see [`Identity`]'s `created`).
    pub fn created(&self) -> u64 {
        self.identity.get().created
    }

    /// The client id of the process that created this one; zero for a boot's program.
    pub fn parent_id(&self) -> u32 {
        self.identity.get().parent_id
    }

    /// Name the System process the creator of this one, which the kernel loaded itself and which
    /// has not run yet: Windows 2000's phase 1 creates smss with the System process as its parent
    /// (`crate::process::smss`). The identity is copied out and written back whole under the
    /// process lock, as every copy is: a walk reading it meanwhile sees the old one or the new one.
    /// Nothing else ever writes a live process's identity, so no write comes between the two.
    #[cfg(target_arch = "x86")]
    pub fn adopt_by_system(&self) {
        let identity = Identity {
            parent_id: super::SYSTEM_PROCESS_ID,
            ..self.identity.get()
        };
        self.identity.renew(identity);
    }

    /// The boot's program the process runs as (its 1-based index); none for a child.
    pub fn leg(&self) -> Option<u32> {
        self.identity.get().leg
    }

    /// The process's object.
    pub fn object(&self) -> crate::ob::ObjectId {
        self.identity.get().object
    }

    /// The process's page-directory frame.
    pub fn dir_phys(&self) -> PhysAddr {
        self.identity.get().dir_phys
    }

    /// The scheduling record's address: what the process's threads' owner and address-space
    /// pointers are, and what the dispatcher's calls on the process take.
    pub fn sched_ptr(&self) -> *mut SchedProcess {
        self.sched.as_ptr()
    }

    /// The scheduling record, to read, for as long as the caller borrows the dispatcher.
    pub fn sched<'a>(
        &'a self,
        dispatcher: &'a crate::sched::dispatcher::Dispatcher,
    ) -> &'a SchedProcess {
        self.sched.get(dispatcher)
    }

    /// The kernel stacks the process's threads hold: one per attached thread (see
    /// [`SchedProcess::stack_count`]). A process that never had a thread holds none: its record's
    /// sentinel reads as 0.
    pub fn stack_count(&self) -> u16 {
        let count = crate::level::raised::<crate::level::Dispatch, _>(|dispatch| {
            self.sched(&crate::sched::DISPATCHER.get(dispatch))
                .stack_count()
        });
        if count == crate::sched::process::NO_THREADS {
            0
        } else {
            count
        }
    }

    /// The process's base priority (KPROCESS's BasePriority).
    pub fn base_priority(&self) -> i8 {
        crate::level::raised::<crate::level::Dispatch, _>(|dispatch| {
            self.sched(&crate::sched::DISPATCHER.get(dispatch))
                .base_priority()
        })
    }

    /// How many threads of other processes run attached to the process's address space.
    pub fn attach_count(&self) -> u16 {
        crate::level::raised::<crate::level::Dispatch, _>(|dispatch| {
            self.sched(&crate::sched::DISPATCHER.get(dispatch))
                .attach_count()
        })
    }

    /// Run `f` on the handle table, locked.
    pub fn with_handles<R>(&self, f: impl FnOnce(&mut HandleTable) -> R) -> R {
        locked(&self.handles, f)
    }

    /// Run `f` on the address space, locked: never across a wait, a hold of the directory or a
    /// copy of user memory (the page-fault path takes this lock). The space's commit quota
    /// ([`AddressSpace::quota`]) is taken and discharged under the same lock, by the services
    /// whose calls charge or discharge it.
    pub fn with_space<R>(&self, f: impl FnOnce(&mut AddressSpace) -> R) -> R {
        locked(&self.space, f)
    }

    /// Run `f` on the process's working set, locked: its resident pages and its limits (see
    /// [`crate::mem::ws`]). Never across a wait, a hold of the directory or a copy of user
    /// memory.
    pub fn with_working_set<R>(&self, f: impl FnOnce(&mut WorkingSet) -> R) -> R {
        locked(&self.working_set, f)
    }

    /// Drop the working set with the process's pages at its deletion (see `release_contents`):
    /// every resident page goes with the address space's walk. The next process's creation resets
    /// the set.
    pub fn clear_working_set(&self) {
        self.with_working_set(WorkingSet::clear)
    }

    /// The entry a handle names in the table; none when it names nothing.
    pub fn lookup_handle(&self, handle: u32) -> Option<crate::ob::Entry> {
        self.with_handles(|table| table.lookup(handle))
    }

    /// Whether the handle table can take no handle more: no slot is free and no page is left for
    /// the next one (the table grows on demand, with no cap of its own).
    pub fn handles_full(&self) -> bool {
        self.with_handles(|table| table.is_full())
    }

    /// The console handles (the console server serves them).
    pub fn console(&self) -> rtl::console::Handles {
        locked(&self.state, |state| state.console)
    }

    /// Set the console handles: a new process's, its creator's inheritable ones.
    pub fn set_console(&self, console: rtl::console::Handles) {
        locked(&self.state, |state| state.console = console);
    }

    /// Run `f` on the console handles, locked: the console server's call, which `f` serves at the
    /// dispatch level (a raise from the lock's level).
    pub fn with_console<R>(&self, f: impl FnOnce(&mut rtl::console::Handles) -> R) -> R {
        locked(&self.state, |state| f(&mut state.console))
    }

    /// The process group the process belongs to: its leader's client id.
    pub fn process_group(&self) -> u32 {
        locked(&self.state, |state| state.process_group)
    }

    /// Put the process in the group whose leader's client id is `group`: its creator's group, or
    /// one of its own (CreateProcess's CREATE_NEW_PROCESS_GROUP), as Windows 2000's base server
    /// decides when the creator announces the process.
    pub fn set_process_group(&self, group: u32) {
        locked(&self.state, |state| state.process_group = group);
    }

    /// Whether the process is terminating: its end is decided and held for its last thread, or it
    /// was terminated with no thread. It takes no new thread then.
    pub fn terminating(&self) -> bool {
        locked(&self.state, |state| {
            state.ending || state.handed_end.is_some()
        })
    }

    /// Why the process ended; none while it runs.
    pub fn end(&self) -> Option<exit::ProcessEnd> {
        locked(&self.state, |state| state.end)
    }

    /// Whether the process has ended and is not torn down yet.
    pub fn awaits_teardown(&self) -> bool {
        locked(&self.state, |state| state.end.is_some() && !state.torn_down)
    }

    /// Whether the teardown has run.
    pub fn torn_down(&self) -> bool {
        locked(&self.state, |state| state.torn_down)
    }

    /// The subsystem registration the process made (see [`super::subsys`]); none when it
    /// registered none.
    pub fn subsystem(&self) -> Option<super::subsys::Registration> {
        locked(&self.state, |state| state.subsystem)
    }

    /// Record the process's subsystem registration, but only while the process is still live:
    /// the liveness check and the set hold the state lock together, so the process cannot end
    /// between them. STATUS_INVALID_PARAMETER for one that has ended or whose deletion has begun
    /// (its reap is due or done, and a registration set then would never be read by it).
    pub fn try_set_subsystem(
        &self,
        registration: super::subsys::Registration,
    ) -> Result<(), crate::status::NtStatus> {
        locked(&self.state, |state| {
            if state.end.is_some() || state.deleting {
                return Err(crate::status::STATUS_INVALID_PARAMETER);
            }
            state.subsystem = Some(registration);
            Ok(())
        })
    }

    /// The process's connection to win32k, once its first win32k service made it.
    pub fn win32k(&self) -> Option<crate::win32k::winsta::Connection> {
        locked(&self.state, |state| state.win32k)
    }

    /// Record the process's connection to win32k.
    pub fn set_win32k(&self, connection: crate::win32k::winsta::Connection) {
        locked(&self.state, |state| state.win32k = Some(connection));
    }

    /// The process's priority class (PROCESS_PRIORITY_CLASS_*).
    pub fn priority_class(&self) -> u8 {
        locked(&self.state, |state| state.priority_class)
    }

    /// Record the process's priority class (the scheduling side is the caller's).
    pub fn set_priority_class(&self, class: u8) {
        locked(&self.state, |state| state.priority_class = class);
    }

    /// Whether the process is in the foreground (see [`foreground`]).
    pub fn foreground(&self) -> bool {
        locked(&self.state, |state| state.foreground)
    }

    /// Put the process in the foreground or the background, as Windows 2000's
    /// PsSetProcessPriorityByClass does: its threads' quantum and foreground boost the ones its
    /// state and priority class take from the quantum table ([`Process::take_quantum_table`]),
    /// then its base priority set again — `base`, or the one it has — which hands each of its
    /// threads a fresh quantum and clears its decay (KeSetPriorityProcess,
    /// [`crate::sched::dispatcher::Dispatcher::set_process_priority`]).
    pub fn set_priority_by_class(&self, foreground: bool, base: Option<i8>) {
        let class = locked(&self.state, |state| {
            state.foreground = foreground;
            state.priority_class
        });
        crate::level::raised::<crate::level::Dispatch, _>(|dispatch| {
            let mut dispatcher = crate::sched::DISPATCHER.get(dispatch);
            let sched = self.sched.get_mut(&mut dispatcher);
            foreground::apply(&foreground::table(), sched, foreground, class);
            let base = base.unwrap_or(sched.base_priority());
            dispatcher.set_process_priority(self.sched_ptr(), base);
        });
    }

    /// Take a new quantum table's values, as Windows 2000's PsChangeQuantumTable does for each
    /// process when Win32PrioritySeparation changes while the system runs: the thread quantum and
    /// the foreground boost its state and priority class take from `table`. Nothing else: its
    /// threads take the new quantum at their next reset, and each wait's end from now on reads the
    /// new boost.
    pub fn take_quantum_table(&self, table: &foreground::QuantumTable) {
        let (foreground, class) = locked(&self.state, |state| {
            (state.foreground, state.priority_class)
        });
        crate::level::raised::<crate::level::Dispatch, _>(|dispatch| {
            let mut held = crate::sched::DISPATCHER.get(dispatch);
            foreground::apply(table, self.sched.get_mut(&mut held), foreground, class);
        });
    }

    /// The process's hard-error mode.
    pub fn hard_error_mode(&self) -> u32 {
        locked(&self.state, |state| state.hard_error_mode)
    }

    /// Set the process's hard-error mode.
    pub fn set_hard_error_mode(&self, mode: u32) {
        locked(&self.state, |state| state.hard_error_mode = mode);
    }

    /// Decide the process's end — NtTerminateProcess's, or a fault's — for whichever of its threads
    /// exits last (see [`exit::ThreadEnd::last_thread_end`]), and close it to new threads. The
    /// first decision stands: a later one, from a thread that had not taken its exit APC yet, or a
    /// second termination racing the first, changes nothing. Returns whether this one was the
    /// first.
    pub fn decide_end(&self, end: exit::ProcessEnd) -> bool {
        let first = locked(&self.state, |state| {
            let first = state.handed_end.is_none() && !state.ending;
            if first {
                state.handed_end = Some(end);
            }
            first
        });
        self.close_to_threads();
        first
    }

    /// The process takes no new thread from here on (see [`super::ordinals::Ordinals::close`]).
    /// Host builds have no directory to keep the ordinals in.
    fn close_to_threads(&self) {
        #[cfg(target_arch = "x86")]
        crate::ob::locked(|directory| {
            if let Some(ordinals) = directory.ordinals(self.object()) {
                ordinals.close();
            }
        });
    }

    /// The end decided for the process, held for its last thread; none unless NtTerminateProcess
    /// or a fault decided one.
    pub fn handed_end(&self) -> Option<exit::ProcessEnd> {
        locked(&self.state, |state| state.handed_end)
    }

    /// Record why the process ended: its last thread's exit, once.
    pub fn set_end(&self, end: exit::ProcessEnd) {
        locked(&self.state, |state| {
            assert!(state.end.is_none(), "a process ends once");
            state.end = Some(end);
        });
    }

    /// Mark a process with no thread terminated (see `threads::terminate_process`), and close it
    /// to new threads. Returns whether this was the first termination decided for it: false for a
    /// process terminated, or whose end is decided, already.
    pub fn mark_terminated(&self) -> bool {
        let first = locked(&self.state, |state| {
            let first = state.handed_end.is_none() && !state.ending;
            state.ending = true;
            first
        });
        self.close_to_threads();
        first
    }

    /// The process has ended, step 3 of its end (see [`crate::process`]): its object signals with
    /// `end`'s exit code, and its waiters wake. The last thread's exit signals it, after its own
    /// object, before its switch away selects the next thread.
    #[cfg(target_arch = "x86")]
    pub fn signal_end(&self, end: exit::ProcessEnd) {
        crate::ob::signal_process_end(self.object(), end.exit_status());
    }
}

#[cfg(test)]
pub(in crate::process) mod tests {
    use super::*;
    use crate::process::FIRST_CLIENT_ID;
    use crate::sched::thread::{Thread, ThreadId, NO_GATE_SLOT};

    /// A process record as the tests build it: by value, at `dir`, standing for a made-up process
    /// object.
    pub(in crate::process) fn record_at(dir: u32) -> Process {
        let mut process = Process::empty();
        process.sched = PinnedProcess::new(PhysAddr::new(dir), 8);
        *process.identity.get_mut() = Identity {
            name: ProcessName::new(b"fixture"),
            id: FIRST_CLIENT_ID,
            serial: 0,
            created: 0,
            parent_id: 0,
            leg: None,
            object: crate::ob::ObjectId {
                kind: crate::ob::ObjectType::Process,
                index: 0,
                generation: 0,
            },
            dir_phys: PhysAddr::new(dir),
        };
        process
    }

    pub(in crate::process) fn fresh_process() -> Box<Process> {
        Box::new(record_at(0x0090_0000))
    }

    /// A fresh record with the serial `serial` (the fresh ones all have serial 0).
    pub(in crate::process) fn fresh_process_with_serial(serial: u32) -> Box<Process> {
        let mut process = fresh_process();
        process.identity.get_mut().serial = serial;
        process
    }

    /// A fresh record: no end under way, none recorded.
    #[test]
    fn a_fresh_process_is_not_ending() {
        let process = fresh_process();
        assert!(!process.terminating());
        assert!(process.end().is_none() && !process.awaits_teardown());
    }

    /// A fresh process: its scheduling record on its directory; the process owns no gate stack of
    /// its own, its threads do.
    #[test]
    fn fresh_process_state_starts_clean() {
        crate::sched::testkit::dispatcher();
        let process = fresh_process();
        assert_eq!(process.name().as_str(), "fixture");
        assert_eq!(process.dir_phys(), PhysAddr::new(0x0090_0000));
        assert_eq!(process.base_priority(), 8);
        assert_eq!(process.attach_count(), 0);
        assert_eq!(Thread::new(ThreadId(0)).gate_slot(), NO_GATE_SLOT);
        assert_eq!(process.with_handles(|table| table.live()), 0);
        assert_eq!(process.priority_class(), NORMAL_PRIORITY_CLASS);
        assert_eq!(process.hard_error_mode(), DEFAULT_HARD_ERROR_MODE);
        assert_eq!(process.console(), rtl::console::Handles::standard());
    }

    /// A fresh record carries an empty working set with the default limits, as its own part
    /// locked apart from the rest; the deletion drops the set with the process's pages, keeping
    /// the limits, and a record taken over for a new process starts over at the defaults.
    #[test]
    fn a_process_carries_its_working_set_from_creation_to_teardown() {
        let process = fresh_process();
        process.with_working_set(|ws| {
            assert!(ws.is_empty());
            assert_eq!(
                (ws.min(), ws.max()),
                (crate::mem::ws::DEFAULT_MIN, crate::mem::ws::DEFAULT_MAX)
            );
        });
        process.with_working_set(|ws| {
            assert!(ws.insert(0x0040_0000));
            assert!(ws.insert(0x0040_1000));
            assert!(ws.contains(0x0040_0000));
            assert_eq!(ws.len(), 2);
        });
        // Its lock is its own, like the other parts': taken and released apart.
        assert!(process.with_space(|space| space.region_at(0x0040_0000).is_none()));
        process.with_working_set(|ws| assert_eq!(ws.len(), 2));

        // The deletion drops the set with the process's pages...
        process.clear_working_set();
        process.with_working_set(|ws| {
            assert!(ws.is_empty());
            assert_eq!(
                (ws.min(), ws.max()),
                (crate::mem::ws::DEFAULT_MIN, crate::mem::ws::DEFAULT_MAX),
                "the limits survive the drop"
            );
        });
        // ...and a record taken over for a new process starts over at the defaults.
        process.with_working_set(|ws| {
            assert!(ws.insert(0x0050_0000));
            ws.reset();
            assert!(ws.is_empty());
            assert_eq!(
                (ws.min(), ws.max()),
                (crate::mem::ws::DEFAULT_MIN, crate::mem::ws::DEFAULT_MAX)
            );
        });
    }

    /// A part's lock is never taken inside another's: a hold is the change itself, nothing more.
    #[test]
    #[should_panic(expected = "a process's lock taken above the passive level")]
    fn a_part_is_never_locked_inside_another() {
        let process = fresh_process();
        process.with_space(|_| process.lookup_handle(4));
    }

    /// A termination's exit APC whose normal half does nothing: the host model never runs it.
    fn exit_normal(_thread: ThreadId, _status: usize, _argument1: usize, _argument2: usize) {}

    /// ExitProcess racing a remote thread's own ExitThread: the remote thread, inside its exit
    /// with status 0 (its queue closed, its termination its own), is switched away before its
    /// last-thread check; the main thread's ExitProcess(3) decides the end, passes the remote
    /// thread (a thread running its own exit is not terminated again) and retires, not the last;
    /// the remote thread then retires last. The process ends with ExitProcess's 3, as the spawn
    /// fixture's remoteexit capture shows, not with the last thread's 0.
    #[test]
    fn exit_process_outlives_a_remote_thread_that_retires_last() {
        use exit::{ProcessEnd, ThreadEnd};
        let process = Box::leak(Box::new(record_at(0x0090_0000)));
        let mut dispatcher = crate::sched::testkit::dispatcher();
        let main = crate::sched::testkit::thread(process.sched_ptr());
        let mut remote = crate::sched::testkit::thread(process.sched_ptr());

        // The remote thread's ExitThread(0) has begun: no termination reaches it any more.
        remote.exiting = true;
        remote.terminate_pending = true;
        dispatcher.close_apc_queue(remote.id());

        // The main thread's ExitProcess(3): the end decided, the remote thread passed over.
        dispatcher.enter(main.id());
        assert!(process.decide_end(ProcessEnd::Exited(3)));
        assert!(!dispatcher.request_termination(remote.id(), exit_normal, 3));
        assert_eq!(process.stack_count(), 2, "the main thread is not the last");
        dispatcher.terminate();

        // The remote thread's exit resumes and finds itself the last.
        dispatcher.enter(remote.id());
        assert_eq!(process.stack_count(), 1);
        assert_eq!(
            ThreadEnd::Exit(0).last_thread_end(process.handed_end()),
            ProcessEnd::Exited(3)
        );
    }
}
