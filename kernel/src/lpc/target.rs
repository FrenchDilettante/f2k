//! The LPC database on the target: its lock (LpcpLock), the queues' semaphores and the waitable
//! ports' events, and the kernel's calls the port services and the object manager make; the
//! connections' are `super::connecting`'s.

use rtl::nt::lpc::LPC_DATAGRAM;
use rtl::nt::ClientId;

use super::*;
use crate::interrupt::irql;
use crate::level::{At, Dispatch, Passive};
use crate::sched::dispatcher::Dispatcher;
use crate::sched::event::{Event, EventKind};
use crate::sched::semaphore::Semaphore;
use crate::sched::wait::{self, WaitMode, WaitReason, WaitableId};
use crate::slots::{entries_per_page, Record, SideTable, KERNEL_PAGES};
use crate::sync::field::field_ptr;
use crate::sync::{ShortGuard, ShortLock};

/// The LPC database behind LpcpLock (see the module notes).
pub(super) static LOCK: ShortLock<Lpc> = ShortLock::new(Lpc::new());

/// The priority increment a message's arrival grants its receiver (LPC_RELEASE_WAIT_INCREMENT).
pub(super) const LPC_RELEASE_WAIT_INCREMENT: i8 = 1;

/// A queue semaphore's ceiling (Windows 2000's KeInitializeSemaphore(.., 0, 0x7FFFFFFF)).
const QUEUE_LIMIT: i32 = i32::MAX;

/// A port's waitables, at its body's index: the semaphore its queue's receivers wait on (a count
/// per message queued: LPCP_PORT_QUEUE's Semaphore) and a waitable port's event (WaitEvent: a
/// notification event, set while its queue holds a message). Named by their addresses in the
/// dispatcher database ([`WaitableId::Embedded`]) when their chunk is made, and reached only
/// through the dispatcher from then on.
#[repr(C)]
struct PortWaits {
    semaphore: Semaphore,
    event: Event,
}

// SAFETY: a record's headers are touched directly once, by `write_fresh` as its chunk is made,
// before the side table publishes the chunk (a Release swap its readers' Acquire loads pair with),
// so no thread on any processor can wait on them or signal them yet. From then on only the
// dispatcher reaches them, by address, under the dispatcher lock (KiDispatcherLock); the
// semaphore's ceiling is never read here (the release passes its own).
unsafe impl Sync for PortWaits {}

// SAFETY: writes a whole record, named at its final address.
unsafe impl Record for PortWaits {
    unsafe fn write_fresh(at: *mut Self, _: u32) {
        let waits = PortWaits {
            semaphore: Semaphore::new(QUEUE_LIMIT),
            event: Event::new(EventKind::Notification, false),
        };
        // SAFETY: the caller's contract: `at` is the record's final address, unpublished.
        unsafe { at.write(waits) };
        // SAFETY: written just above, and unpublished: no one else reaches it.
        unsafe { (*at).semaphore.init() };
        // SAFETY: as above.
        unsafe { (*at).event.init() };
    }
}

/// The ports' waitables, at their bodies' indices: made with the port, from the nonpaged pool,
/// outside the lock's state (whose holder borrows it whole), and kept at their peak, so a header
/// never moves. Nothing waits on a port's whose body is free: every waiter holds the port's object,
/// which holds the body.
static WAITS: SideTable<PortWaits, { entries_per_page::<PortWaits>() }> = SideTable::new();

/// The record of the port at `port`'s index, made with it: its address.
fn waits(port: PortId) -> *mut PortWaits {
    WAITS
        .address(port.index.into())
        .expect("a port's waitables made with the port")
        .as_ptr()
}

/// The queue semaphore's name: its header's address. No reference to it is formed.
fn semaphore_id(port: PortId) -> WaitableId {
    let semaphore = field_ptr!(waits(port), PortWaits, semaphore);
    let header = field_ptr!(semaphore, Semaphore, waitable);
    WaitableId::Embedded(core::ptr::NonNull::new(header).expect("a record is not null"))
}

/// The waitable port's event's name, as a wait on its handle takes it (see
/// `crate::nt::sync::waitable_of`): its header's address. The caller holds the port's object.
pub fn event_id(port: PortId) -> WaitableId {
    let event = field_ptr!(waits(port), PortWaits, event);
    let header = field_ptr!(event, Event, waitable);
    WaitableId::Embedded(core::ptr::NonNull::new(header).expect("a record is not null"))
}

/// Run `f` on the locked database: the bridge for code that holds no passive token (the object
/// manager's follow-ups), which it makes for the hold.
///
/// # Panics
///
/// The processor is above the passive level: inside a short lock already, or raised.
fn locked<R>(f: impl FnOnce(&mut ShortGuard<'_, Lpc>) -> R) -> R {
    assert_eq!(
        crate::pcr::pcr().current(),
        irql::PASSIVE,
        "the LPC lock's bridge entered above the passive level"
    );
    // SAFETY: a passive entry (see `At::enter`): the ledger reads the passive level, and the
    // token stays on this thread, dropped with this frame.
    let mut passive = unsafe { At::<Passive>::enter() };
    let mut guard = LOCK.lock(&mut passive);
    f(&mut guard)
}

/// Run `f` on the dispatcher, raised from the lock's holder: the LPC lock, then the dispatcher's
/// (the design's order).
pub(super) fn with_dispatcher<R>(
    guard: &mut ShortGuard<'_, Lpc>,
    f: impl FnOnce(&mut Dispatcher) -> R,
) -> R {
    let mut dispatch = guard.apc().raise::<Dispatch>();
    let mut dispatcher = crate::sched::DISPATCHER.get(&mut dispatch);
    f(&mut dispatcher)
}

/// The running thread's CLIENT_ID (PsGetCurrentThread's Cid): its process's id and its own.
pub(super) fn current_client() -> ClientId<u32> {
    let thread = crate::sched::current_thread();
    let unique_thread = crate::level::raised::<Dispatch, _>(|dispatch| {
        crate::sched::DISPATCHER
            .get(dispatch)
            .thread(thread)
            .thread_id()
    });
    ClientId {
        unique_process: crate::process::current().id(),
        unique_thread,
    }
}

/// A new port of `kind` (LpcpCreatePort's body, before its object): made by the running thread,
/// its waitables made at its index and emptied (a count of zero, the event clear).
/// STATUS_INSUFFICIENT_RESOURCES when no page is left.
pub fn create_port(
    passive: &mut At<Passive>,
    kind: PortKind,
    waitable: bool,
) -> Result<PortId, NtStatus> {
    let creator = current_client();
    let mut guard = LOCK.lock(passive);
    let port = guard
        .create_port(kind, waitable, creator, &KERNEL_PAGES)
        .ok_or(STATUS_INSUFFICIENT_RESOURCES)?;
    if WAITS.ensure(port.index.into(), &KERNEL_PAGES).is_err() {
        guard.delete_port(port);
        return Err(STATUS_INSUFFICIENT_RESOURCES);
    }
    with_dispatcher(&mut guard, |dispatcher| {
        dispatcher.header_mut(semaphore_id(port)).signal_state = 0;
        dispatcher.reset_event(event_id(port));
    });
    Ok(port)
}

/// Queue a datagram (NtRequestPort's): `message`, its header checked and its data copied in by the
/// caller, sent through `port` by the running thread: stamped LPC_DATAGRAM with the thread's
/// CLIENT_ID and a fresh id, queued on the port the kind says ([`Lpc::datagram_queue`]), its
/// receivers' semaphore released and a waitable port's event set, all in one hold.
pub fn request_port(
    passive: &mut At<Passive>,
    port: PortId,
    message: &MessageBuf,
) -> Result<(), NtStatus> {
    let sender = current_client();
    send_datagram(passive, port, message, sender)
}

/// [`request_port`] with the sender `sender` named, for a kernel thread that has no current
/// process to name (a system thread's datagram is stamped with the System process's CLIENT_ID).
pub fn send_datagram(
    passive: &mut At<Passive>,
    port: PortId,
    message: &MessageBuf,
    sender: ClientId<u32>,
) -> Result<(), NtStatus> {
    let mut stamped = *message;
    stamped.header.kind = LPC_DATAGRAM;
    stamped.header.client_id = sender;
    let mut guard = LOCK.lock(passive);
    let (queue, context) = guard.datagram_queue(port)?;
    let queued = guard.send(queue, &stamped, context, &KERNEL_PAGES)?;
    signal(&mut guard, queued);
    Ok(())
}

/// A message's arrival: its queue's semaphore released, and a waitable port's event set, with
/// the lock held (so no close resets them between the queueing and the release).
pub(super) fn signal(guard: &mut ShortGuard<'_, Lpc>, queued: Queued) {
    with_dispatcher(guard, |dispatcher| {
        let released = dispatcher.release_count(
            semaphore_id(queued.port),
            QUEUE_LIMIT,
            1,
            LPC_RELEASE_WAIT_INCREMENT,
        );
        debug_assert!(released.is_ok(), "a queue's count stays below its ceiling");
        if queued.waitable {
            dispatcher.set_event(event_id(queued.port), LPC_RELEASE_WAIT_INCREMENT);
        }
    });
}

/// What a receive came back with: a message, or the wait's own status (STATUS_TIMEOUT, or
/// STATUS_USER_APC for a thread being ended). Returned once, by value, to its service's frame.
#[allow(clippy::large_enum_variant)]
pub enum Receive {
    Message(Received),
    Woken(NtStatus),
}

/// Receive the next message through `port` (NtReplyWaitReceivePort's wait): wait on its receive
/// queue's semaphore (WrLpcReceive, a user-mode wait, not alertable) for at most `timeout` (100 ns
/// units, relative; none: forever), then take the first message under the lock, a waitable
/// port's event reset once its queue is empty. The caller holds the port's object for the call,
/// which holds the queue. STATUS_UNSUCCESSFUL when the queue was emptied between the wake and the
/// take (its port's last handle closed meanwhile).
pub fn receive(
    passive: &mut At<Passive>,
    port: PortId,
    timeout: Option<i64>,
) -> Result<Receive, NtStatus> {
    let queue = LOCK.lock(passive).receive_queue(port)?;
    let semaphore = semaphore_id(queue);
    let status = wait::wait_current_with(|dispatcher, thread, stamp, replay| {
        let timeout = wait::replay_timeout(
            dispatcher.thread(thread),
            replay,
            timeout,
            stamp.interrupt_time,
        );
        dispatcher.wait_for(
            thread,
            semaphore,
            WaitReason::WrLpcReceive,
            WaitMode::User,
            false,
            timeout,
            stamp,
        )
    });
    if status != STATUS_SUCCESS {
        return Ok(Receive::Woken(status));
    }
    let thread = crate::sched::current_thread().0;
    let mut guard = LOCK.lock(passive);
    let received = guard
        .receive(queue, thread, &KERNEL_PAGES)?
        .ok_or(STATUS_UNSUCCESSFUL)?;
    let waitable = guard.port(queue).is_some_and(|body| body.waitable);
    if waitable && received.emptied {
        with_dispatcher(&mut guard, |dispatcher| {
            dispatcher.reset_event(event_id(queue));
        });
    }
    Ok(Receive::Message(received))
}

/// The port's last handle closed (the object manager's [`crate::ob::Followup::PortClose`]): its
/// queue destroyed when it has one, its semaphore's count and its event cleared with it.
pub fn close_port(port: PortId) {
    locked(|guard| {
        if guard.close_port(port) {
            with_dispatcher(guard, |dispatcher| {
                dispatcher.header_mut(semaphore_id(port)).signal_state = 0;
                dispatcher.reset_event(event_id(port));
            });
        }
    });
}

/// The port's object went (the object manager's [`crate::ob::Followup::PortDelete`]): its body
/// and what its queue still holds are freed (a connection port's once no communication port names
/// it); a client a server port's accept left uncompleted is refused. Nothing waits on its
/// waitables but through a port that names it: every waiter held one.
pub fn delete_port(port: PortId) {
    locked(|guard| {
        super::connecting::withdraw(guard, port);
        guard.delete_port(port)
    });
}

/// The client that made `port` (a connection port's server: LPCP_PORT_OBJECT's ServerProcess);
/// none for a port gone.
pub fn creator(passive: &mut At<Passive>, port: PortId) -> Option<ClientId<u32>> {
    LOCK.lock(passive).port(port).map(|body| body.creator)
}
