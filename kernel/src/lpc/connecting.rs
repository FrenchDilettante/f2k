//! Connections on the target: each thread's reply semaphore (ETHREAD's LpcReplySemaphore, which a
//! connecting client waits on), and the calls NtConnectPort, NtAcceptConnectPort and
//! NtCompleteConnectPort make on the database (see `super::connect`'s notes).
//!
//! A client resets its semaphore, queues its request and releases the connection port's
//! semaphore in one hold of the lock, then waits; the server's refusal or completion releases the
//! client's semaphore inside its own hold. The client, woken, takes its answer under the lock:
//! none there yet (a wake that was not the answer's) sends it back to its wait, and a wait ended
//! by its thread's termination gives the connection up, so a later accept finds nothing.

use rtl::nt::ClientId;

use super::target::{current_client, signal, with_dispatcher, LOCK, LPC_RELEASE_WAIT_INCREMENT};
use super::{ConnectId, Lpc, Outcome, PortId};
use crate::level::{At, Passive};
use crate::sched::semaphore::Semaphore;
use crate::sched::wait::{self, WaitMode, WaitReason, WaitableId};
use crate::slots::{entries_per_page, Record, SideTable, KERNEL_PAGES};
use crate::status::*;
use crate::sync::field::field_ptr;
use crate::sync::ShortGuard;

/// A reply semaphore's ceiling (Windows 2000's KeInitializeSemaphore(.., 0, 1)).
const REPLY_LIMIT: i32 = 1;

/// A thread's reply semaphore, at its thread record's index.
#[repr(C)]
struct ReplyWait {
    semaphore: Semaphore,
}

// SAFETY: as `super::target`'s port waitables': the header is touched directly once, by
// `write_fresh` as its chunk is made, before the side table publishes the chunk (a Release swap its
// readers' Acquire loads pair with); from then on only the dispatcher reaches it, by address, under
// the dispatcher lock.
unsafe impl Sync for ReplyWait {}

// SAFETY: writes a whole record, named at its final address.
unsafe impl Record for ReplyWait {
    unsafe fn write_fresh(at: *mut Self, _: u32) {
        let wait = ReplyWait {
            semaphore: Semaphore::new(REPLY_LIMIT),
        };
        // SAFETY: the caller's contract: `at` is the record's final address, unpublished.
        unsafe { at.write(wait) };
        // SAFETY: written just above, and unpublished: no one else reaches it.
        unsafe { (*at).semaphore.init() };
    }
}

/// The threads' reply semaphores, made as each thread first connects and kept at their peak, so a
/// header never moves.
static REPLIES: SideTable<ReplyWait, { entries_per_page::<ReplyWait>() }> = SideTable::new();

/// The reply semaphore's name of the thread record `thread`, made already: its header's address.
fn reply_id(thread: u16) -> WaitableId {
    let record = REPLIES
        .address(thread.into())
        .expect("a thread's reply semaphore made before its use")
        .as_ptr();
    let semaphore = field_ptr!(record, ReplyWait, semaphore);
    let header = field_ptr!(semaphore, Semaphore, waitable);
    WaitableId::Embedded(core::ptr::NonNull::new(header).expect("a record is not null"))
}

/// Wake the client on thread record `thread`: its reply semaphore released, the lock held.
fn wake(guard: &mut ShortGuard<'_, Lpc>, thread: u16) {
    with_dispatcher(guard, |dispatcher| {
        let released =
            dispatcher.release_count(reply_id(thread), REPLY_LIMIT, 1, LPC_RELEASE_WAIT_INCREMENT);
        debug_assert!(released.is_ok(), "one answer per connection");
    });
}

/// How a connect's wait ended: the server's answer, or the wait's own status (STATUS_USER_APC for
/// a thread being ended), the connection then given up. Returned once, by value, to its service's
/// frame.
#[allow(clippy::large_enum_variant)]
pub enum Connected {
    Answer(Outcome),
    Woken(NtStatus),
}

/// The client's half of NtConnectPort: the running thread asks the connection port `connection`
/// for a connection through its new client port `client_port`, offering `info`, and waits
/// (Executive, a user-mode wait, not alertable) for the server's answer.
pub fn connect(
    passive: &mut At<Passive>,
    connection: PortId,
    client_port: PortId,
    info: &[u8],
) -> Result<Connected, NtStatus> {
    let client = current_client();
    let thread = crate::sched::current_thread().0;
    REPLIES
        .ensure(thread.into(), &KERNEL_PAGES)
        .map_err(|_| STATUS_INSUFFICIENT_RESOURCES)?;
    let reply = reply_id(thread);
    let connect: ConnectId = {
        let mut guard = LOCK.lock(passive);
        let (queued, connect) = guard.connect(
            connection,
            client_port,
            (client, thread),
            info,
            &KERNEL_PAGES,
        )?;
        with_dispatcher(&mut guard, |dispatcher| {
            dispatcher.header_mut(reply).signal_state = 0;
        });
        signal(&mut guard, queued);
        connect
    };
    loop {
        let status = wait::wait_current_with(|dispatcher, thread, stamp, _| {
            dispatcher.wait_for(
                thread,
                reply,
                WaitReason::Executive,
                WaitMode::User,
                false,
                None,
                stamp,
            )
        });
        let mut guard = LOCK.lock(passive);
        if let Some(outcome) = guard.outcome(connect) {
            return Ok(Connected::Answer(outcome));
        }
        if status != STATUS_SUCCESS {
            guard.abandon(connect);
            return Ok(Connected::Woken(status));
        }
    }
}

/// Whether `client`'s request `message_id` waits for an answer (NtAcceptConnectPort's check before
/// it makes a port): STATUS_REPLY_MESSAGE_MISMATCH otherwise.
pub fn check_waiting(
    passive: &mut At<Passive>,
    client: ClientId<u32>,
    message_id: u32,
) -> Result<(), NtStatus> {
    LOCK.lock(passive)
        .waiting_connect(client, message_id)
        .map(|_| ())
}

/// Refuse `client`'s request `message_id`, leaving `info`: the client wakes now.
pub fn refuse(
    passive: &mut At<Passive>,
    client: ClientId<u32>,
    message_id: u32,
    info: &[u8],
) -> Result<(), NtStatus> {
    let mut guard = LOCK.lock(passive);
    let connect = guard.waiting_connect(client, message_id)?;
    if let Some(thread) = guard.refuse(connect, info) {
        wake(&mut guard, thread);
    }
    Ok(())
}

/// Accept `client`'s request `message_id` through the new server communication port `server`,
/// carrying `context`, leaving `info`: the ports linked; the client wakes at the completion.
pub fn accept(
    passive: &mut At<Passive>,
    (client, message_id): (ClientId<u32>, u32),
    server: PortId,
    context: u32,
    info: &[u8],
) -> Result<(), NtStatus> {
    let mut guard = LOCK.lock(passive);
    let connect = guard.waiting_connect(client, message_id)?;
    guard.accept(connect, server, context, info)
}

/// Complete the connection accepted through `server` (NtCompleteConnectPort): its client wakes.
pub fn complete(passive: &mut At<Passive>, server: PortId) -> Result<(), NtStatus> {
    let mut guard = LOCK.lock(passive);
    let thread = guard.complete(server)?;
    wake(&mut guard, thread);
    Ok(())
}

/// A server port's going (its object's deletion): a client its accept left uncompleted is
/// refused and woken.
pub(super) fn withdraw(guard: &mut ShortGuard<'_, Lpc>, server: PortId) {
    if let Some(thread) = guard.withdraw(server) {
        wake(guard, thread);
    }
}
