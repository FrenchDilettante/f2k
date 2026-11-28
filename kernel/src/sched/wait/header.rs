//! The waitable header (Windows 2000's DISPATCHER_HEADER) and the kinds its satisfy rules read.

use core::cell::UnsafeCell;
use core::ptr::NonNull;

use super::{WaitableId, Waiters, WAIT_KIND_MASK};
use crate::sched::list::IndexList;

/// The kind of a waitable object, as the satisfy machinery reads it. The ordinals are stable kernel
/// data: the masked low three bits select the signal-consumption rule, so the timer kinds sit on
/// the event rule through the mask.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum WaitKind {
    /// A manual-reset event: signaled until cleared, and one signal wakes every waiter present.
    NotificationEvent = 0,
    /// An auto-reset event: one signal wakes exactly one waiter, and the satisfy consumes the
    /// signal.
    SynchronizationEvent = 1,
    /// A mutex (the NT mutant): signaled while free, and always for its owner (see
    /// [`crate::sched::mutex`]).
    Mutant = 2,
    /// The thread object: signals once, at termination, forever.
    Thread = 6,
    /// A counting semaphore: its signal state is the count, and one satisfied waiter consumes
    /// exactly one of it.
    Semaphore = 5,
    /// A timer that stays signaled once it expires.
    TimerNotification = 8,
    /// A timer whose signal serves a single waiter.
    TimerSynchronization = 9,
}

impl WaitKind {
    /// Whether satisfying one waiter consumes the object's signal: the synchronization flavors do
    /// (through the three-bit mask, which folds the timer flavors onto the event rule), everything
    /// else does not.
    pub fn consumes_signal(self) -> bool {
        (self as u8 & WAIT_KIND_MASK) == WaitKind::SynchronizationEvent as u8
    }
}

/// The header every waitable object carries: what kind it is, whether it is signaled, and which
/// threads are parked on it — Windows 2000's DISPATCHER_HEADER.
///
/// The header is embedded in its object (a database record, or a structure of its own: a lock, a
/// file object, a device) and lives in a cell: the dispatcher reaches it by its name while the
/// object's owner may hold a shared borrow of the object, as Windows 2000 touches an embedded
/// DISPATCHER_HEADER through its address under the dispatcher lock. Nothing hands out a
/// reference to the cell's contents beyond the dispatcher's own borrow ([`Dispatcher::header`],
/// [`Dispatcher::header_mut`]): an owner reads and writes it by value, through `&self`, like a
/// `Cell`. A shared borrow of the owner, live while the dispatcher changes the header, stays valid
/// across the change, and the address an embedded header's name carries is taken from such a
/// shared borrow ([`Waitable::id`]), so the owner's later reads do not invalidate it either.
///
/// The owner's part of the contract: once something may wait on an embedded header or signal it,
/// the owner reaches the header through shared borrows only (no `&mut` to the owner covering the
/// header), and keeps it at its address.
#[repr(transparent)]
pub struct Waitable(UnsafeCell<Header>);

/// The contents of a waitable header (see [`Waitable`]).
#[repr(C)]
pub struct Header {
    /// The object's kind.
    pub(crate) kind: WaitKind,
    /// The signal state: positive means signaled.
    pub(crate) signal_state: i32,
    /// The wait blocks parked on this object.
    pub(crate) waiters: IndexList<Waiters>,
    /// The header's own name.
    name: Name,
}

/// How a waitable header is named.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Name {
    /// An embedded header before its [`Waitable::init`].
    Unnamed,
    /// An embedded header after its [`Waitable::init`]: named by its address.
    Embedded,
    /// A database record's header, named by its record from its building on.
    Record(WaitableId),
}

impl Waitable {
    /// A fresh, unsignaled header to embed; call [`Waitable::init`] once the owning structure is at
    /// its final address.
    pub const fn new(kind: WaitKind, signal_state: i32) -> Self {
        Waitable(UnsafeCell::new(Header {
            kind,
            signal_state,
            waiters: IndexList::new(),
            name: Name::Unnamed,
        }))
    }

    /// A fresh header of the database record `id`.
    pub const fn with_id(kind: WaitKind, signal_state: i32, id: WaitableId) -> Self {
        Waitable(UnsafeCell::new(Header {
            kind,
            signal_state,
            waiters: IndexList::new(),
            name: Name::Record(id),
        }))
    }

    /// A fresh, signaled header to embed.
    pub const fn signaled(kind: WaitKind) -> Self {
        Self::new(kind, 1)
    }

    /// The header's address, as the wait entries take it ([`Dispatcher::wait_single`]): taken from
    /// this shared borrow, as the name of an embedded header is (see [`Waitable::id`]).
    pub fn address(&self) -> *mut Waitable {
        core::ptr::from_ref(self).cast_mut()
    }

    /// The header's contents, by address: what the dispatcher reaches them through.
    pub(crate) fn as_ptr(&self) -> *mut Header {
        self.0.get()
    }

    /// The header's contents, to change, for the owner holding the header exclusively (building
    /// it, or a test's).
    pub(crate) fn get_mut(&mut self) -> &mut Header {
        self.0.get_mut()
    }

    /// Name an embedded header by its address and empty its waiters; call once the owning
    /// structure is at its final address, before anything waits on it.
    pub fn init(&self) {
        let header = self.as_ptr();
        // SAFETY: a read by value, as `set_signal_state` writes.
        let name = unsafe { (*header).name };
        debug_assert!(
            !matches!(name, Name::Record(_)),
            "a database record's header is named by its record"
        );
        // SAFETY: writes by value, as in `set_signal_state`.
        unsafe { (*header).waiters = IndexList::new() };
        // SAFETY: as above.
        unsafe { (*header).name = Name::Embedded };
    }

    /// The header's name: its record's, or an embedded header's address — taken from this shared
    /// borrow, so the name stays good while the owner keeps to shared borrows (see [`Waitable`]).
    ///
    /// # Panics
    ///
    /// An embedded header before its [`Waitable::init`].
    pub fn id(&self) -> WaitableId {
        // SAFETY: a read of the cell's contents by value; no reference to them is live outside
        // the dispatcher's own borrow, and the dispatcher runs serialized (see `Waitable`).
        match unsafe { (*self.as_ptr()).name } {
            Name::Record(id) => id,
            Name::Embedded => WaitableId::Embedded(NonNull::from(self)),
            Name::Unnamed => panic!("a waitable header is named before it is used"),
        }
    }

    /// The object's kind.
    pub fn kind(&self) -> WaitKind {
        // SAFETY: as in `id`: a read by value.
        unsafe { (*self.as_ptr()).kind }
    }

    /// The signal state: positive means signaled.
    pub fn signal_state(&self) -> i32 {
        // SAFETY: as in `id`: a read by value.
        unsafe { (*self.as_ptr()).signal_state }
    }

    /// Set the signal state, waking nobody: the owner's direct write (a clear, a reset, a set
    /// with no waiter to wake), serialized with the dispatcher as every touch of the header is.
    pub fn set_signal_state(&self, signal_state: i32) {
        // SAFETY: as in `id`: a write by value, no reference to the contents live.
        unsafe { (*self.as_ptr()).signal_state = signal_state }
    }

    /// The waiters list's head.
    pub fn waiters(&self) -> IndexList<Waiters> {
        // SAFETY: as in `id`: a read by value.
        unsafe { (*self.as_ptr()).waiters }
    }

    /// Whether a wait block is parked on the object.
    pub fn has_waiters(&self) -> bool {
        !self.waiters().is_empty()
    }
}
