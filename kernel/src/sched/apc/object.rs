//! The KAPC object: an APC record, its name in the dispatcher database, the queue it joins, and
//! its initialisation (KeInitializeApc).

#[cfg(doc)]
use super::super::dispatcher::Dispatcher;
use super::super::list::{Link, ListKind};
use super::super::thread::ThreadId;

/// Which of a thread's two APC queues an APC belongs to.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum ApcMode {
    /// The kernel queue: delivered by this machinery.
    Kernel = 0,
    /// The user queue: delivered in user mode (see [`crate::user::apc`]).
    User = 1,
}

/// An APC record's name in the dispatcher database.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ApcId {
    /// The thread's builtin suspend APC.
    Suspend(ThreadId),
    /// The thread's exit APC, its termination's.
    Exit(ThreadId),
    /// The completion APC of the waitable timer at its pool index.
    Timer(u16),
    /// A user-APC record (NtQueueApcThread's, Windows 2000's KAPC from the nonpaged pool): its
    /// chunk of the dispatcher's user-APC records, and its place among the chunk's
    /// [`crate::sched::database::USER_APCS`]. Taken for one queuing
    /// ([`Dispatcher::allocate_user_apc`]), given back as it leaves its queue.
    User(u16, u8),
}

/// An APC record names itself: the queueing entry points take the record or its id alike.
impl From<&mut Apc> for ApcId {
    fn from(apc: &mut Apc) -> Self {
        apc.id
    }
}

impl From<&Apc> for ApcId {
    fn from(apc: &Apc) -> Self {
        apc.id
    }
}

/// One thread's APC queue of one mode.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ApcQueue {
    pub thread: ThreadId,
    pub mode: ApcMode,
}

impl ListKind for ApcQueue {
    type Entry = ApcId;
}

/// A normal routine: the code an APC's second half runs on the owning thread, at the passive
/// level, with no dispatcher borrow live. It receives the thread it runs on, plus the context and
/// arguments captured at init and insert. It may block — the suspend APC's does.
pub type NormalRoutine = fn(ThreadId, usize, usize, usize);

/// A kernel routine: the code an APC's first half runs on the owning thread, at the APC level, with
/// no dispatcher borrow live. The slots are in-out: the routine may cancel the normal half (by
/// clearing it) or rewrite what it receives.
pub type KernelRoutine = fn(ApcId, &mut ApcArgs);

/// The in-out slots a delivery hands a kernel routine.
#[derive(Clone, Copy)]
pub struct ApcArgs {
    /// The normal routine to run after the kernel routine, or none to cancel it.
    pub normal_routine: Option<NormalRoutine>,
    /// The context the normal routine receives.
    pub normal_context: usize,
    /// The first argument captured at insert.
    pub system_argument1: usize,
    /// The second argument captured at insert.
    pub system_argument2: usize,
}

/// An APC: a request to run code on one thread.
///
/// It carries its own queue link, so queueing allocates nothing. An APC belongs to its thread
/// while bound to it; it is queued at most once (the insertion flag refuses a double queue).
pub struct Apc {
    /// The queue membership.
    pub(crate) link: Link<ApcQueue>,
    /// The thread the APC runs on, none before its first binding.
    pub(crate) thread: Option<ThreadId>,
    /// The first half: runs above the passive level.
    pub(crate) kernel_routine: KernelRoutine,
    /// The second half: runs at the passive level, on the owning thread. None makes the APC
    /// special.
    pub(crate) normal_routine: Option<NormalRoutine>,
    /// Which of the thread's two queues this APC belongs to.
    pub(crate) mode: ApcMode,
    /// The context the normal routine receives. Forced to zero for a special.
    pub(crate) normal_context: usize,
    /// A user APC's routine: the user-mode address its delivery calls with the context and both
    /// system arguments (Windows 2000 keeps it as the normal routine; here that slot holds the
    /// user-mode marker, [`crate::user::apc::user_normal_routine`]). Zero for a kernel APC.
    pub(crate) user_routine: usize,
    /// The first system argument, captured at insert.
    pub(crate) system_argument1: usize,
    /// The second system argument, captured at insert.
    pub(crate) system_argument2: usize,
    /// Whether the APC is currently in a queue.
    pub(crate) inserted: bool,
    /// The record's own name in the database.
    pub(crate) id: ApcId,
    /// A free user-APC record's successor on the dispatcher's free list (see
    /// [`Dispatcher::allocate_user_apc`]); none otherwise.
    pub(crate) next_free: Option<ApcId>,
}

impl Apc {
    /// A fresh, unbound APC record named `id`.
    pub const fn new(id: ApcId) -> Self {
        Apc {
            link: Link::detached(),
            thread: None,
            kernel_routine: nop_kernel_routine,
            normal_routine: None,
            mode: ApcMode::Kernel,
            normal_context: 0,
            user_routine: 0,
            system_argument1: 0,
            system_argument2: 0,
            inserted: false,
            id,
            next_free: None,
        }
    }

    /// Bind `self` to `thread`: the routines, the mode, and the context. No normal routine
    /// makes the APC special and forces the mode to kernel and the context to zero — a special
    /// has no normal half to receive them.
    pub fn init(
        &mut self,
        thread: impl Into<ThreadId>,
        kernel_routine: KernelRoutine,
        normal_routine: Option<NormalRoutine>,
        mode: ApcMode,
        normal_context: usize,
    ) {
        self.thread = Some(thread.into());
        self.kernel_routine = kernel_routine;
        self.normal_routine = normal_routine;
        if normal_routine.is_some() {
            self.mode = mode;
            self.normal_context = normal_context;
        } else {
            self.mode = ApcMode::Kernel;
            self.normal_context = 0;
        }
        self.inserted = false;
    }

    /// The record's name.
    pub fn id(&self) -> ApcId {
        self.id
    }

    /// The thread the APC is bound to.
    pub fn thread(&self) -> Option<ThreadId> {
        self.thread
    }

    /// Whether the APC is currently in a queue.
    pub fn inserted(&self) -> bool {
        self.inserted
    }

    /// The slots a delivery hands the kernel routine: the normal half and what the APC captured.
    pub(crate) fn args(&self) -> ApcArgs {
        ApcArgs {
            normal_routine: self.normal_routine,
            normal_context: self.normal_context,
            system_argument1: self.system_argument1,
            system_argument2: self.system_argument2,
        }
    }

    /// The queue the APC joins: its thread's, of its mode.
    pub(super) fn queue(&self) -> ApcQueue {
        ApcQueue {
            thread: self.thread.expect("a queued APC is bound to a thread"),
            mode: self.mode,
        }
    }
}

/// A kernel routine that does nothing: the default of an unbound APC and the suspend APC's first
/// half (its work is all in the normal half).
pub fn nop_kernel_routine(_apc: ApcId, _args: &mut ApcArgs) {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sched::apc::rig::*;
    use crate::sched::testkit::{dispatcher, process, thread};

    /// A1: init rules — a null normal routine forces the special defaults (mode kernel, context
    /// zero); a present one honors the caller's mode and context; every record starts detached.
    #[test]
    fn init_rules_null_normal_defaults() {
        let _d = dispatcher();
        let p = process(8);
        let t = thread(p);

        let mut present = crate::sched::testkit::apc();
        present.init(
            t,
            recording_kernel,
            Some(recording_normal),
            ApcMode::User,
            0x99,
        );
        assert_eq!(present.mode, ApcMode::User);
        assert_eq!(present.normal_context, 0x99);
        assert!(present.normal_routine.is_some());
        assert!(!present.inserted());

        let mut null = crate::sched::testkit::apc();
        null.init(t, recording_kernel, None, ApcMode::User, 0x99);
        assert_eq!(null.mode, ApcMode::Kernel, "a special's mode is forced");
        assert_eq!(null.normal_context, 0, "a special's context is forced nil");
        assert!(!null.inserted());

        let mut kernel = crate::sched::testkit::apc();
        kernel.init(
            t,
            recording_kernel,
            Some(recording_normal),
            ApcMode::Kernel,
            0,
        );
        assert_eq!(kernel.mode, ApcMode::Kernel);
    }
}
