//! The local procedure call (LPC): ports, the messages sent through them, and the threads waiting
//! for them, as Windows 2000's LPC component (LpcpXxx) keeps them.
//!
//! # Ports
//!
//! A port is an object of the object manager (`Port`, or `WaitablePort` for NtCreateWaitablePort's)
//! whose state is the LPC database's: the object's record names its body here ([`PortId`]), and the
//! body is reached only under the LPC lock, never the directory's, so a message's path never
//! needs the object manager beyond its handle's look-up. Windows 2000 keeps the body in the object
//! itself; F2K keeps it at an index of its own, made before the object (the LPC lock cannot be
//! taken inside the directory's) and freed by the object's deletion
//! ([`crate::ob::Followup::PortDelete`]).
//!
//! A port is one of four kinds ([`PortKind`]): a server connection port (NtCreatePort with a name),
//! an unconnected communication port (without one: its own connection port and peer), and the two
//! ends of a connection ([`connect`]'s). Its limits are Windows 2000's whatever its creator asked:
//! a message of 0x148 bytes at most, its header included, and 0x104 of connection information.
//!
//! # Messages and queues
//!
//! A message is copied from its sender into a block of the message pool ([`Messages`], the message
//! zone), stamped (the sender's CLIENT_ID, a fresh nonzero id from one counter for every port, its
//! type), and queued last on its port's queue; a receiver takes the first. A queue's receivers
//! wait on a semaphore with a count per message queued (WrLpcReceive), and a waitable port's
//! event is set while its queue holds a message; both are the target's (`target`), at the port's
//! index, outside the lock's state, so the dispatcher reaches them by address.
//!
//! # Locks
//!
//! One lock, LpcpLock's (a short lock, [`crate::sync::ShortLock`]), guards every port's links and
//! queue, the message pool, the message ids and the threads' LPC state. It is never held with the
//! object directory's (two short locks cannot nest), nor across a wait or a user-memory copy: a
//! sender copies its message in before it takes the lock, a receiver copies it out after. Under it,
//! raised to the dispatch level, the dispatcher's lock: a send releases its queue's semaphore and
//! sets its port's event inside the lock, so a queue's count never runs ahead of its messages; a
//! receiver woken by the semaphore takes the lock and finds its message, or none when the port's
//! queue was destroyed meanwhile. Nothing here relies on one processor: every decision is made
//! under the lock, and every wait is re-checked under it after its wake.

mod connect;
#[cfg(target_arch = "x86")]
mod connecting;
mod message;
mod port;
mod queue;
mod security;
#[cfg(target_arch = "x86")]
mod target;
mod thread;

#[cfg_attr(not(target_arch = "x86"), allow(unused_imports))]
pub use connect::{ConnectId, Outcome, INFO};
#[cfg(target_arch = "x86")]
pub use connecting::*;
#[cfg_attr(not(target_arch = "x86"), allow(unused_imports))]
pub use message::{check_datagram, check_fits, MessageBuf};
pub use port::{PortBody, PortId, PortKind};
#[cfg_attr(not(target_arch = "x86"), allow(unused_imports))]
pub use security::check_server_sid;
#[cfg(target_arch = "x86")]
pub use target::*;

use self::connect::Connects;
use self::message::{Message, MessageIds};
use self::queue::Messages;
use self::thread::{ThreadLpc, Threads};
use crate::slots::{per_page, KernelId, Pages, Slots};
use crate::status::*;

/// The port pool: bodies made a page at a time from the nonpaged pool and kept at their peak.
type Ports = Slots<PortBody, KernelId<PortBody>, { per_page::<PortBody>() }>;

/// The LPC database: every port's body, the message pool, the message ids, the connections being
/// made and the threads' LPC state, behind the LPC lock (see the module notes).
pub struct Lpc {
    ports: Ports,
    connects: Connects,
    messages: Messages,
    ids: MessageIds,
    threads: Threads,
}

/// What a send queued, for its caller to signal under the lock: the queue's port (its index names
/// its semaphore and event) and whether it is waitable.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Queued {
    pub port: PortId,
    pub waitable: bool,
    pub message_id: u32,
}

/// What a receive took: the message, the PortContext of the port it came through, and whether the
/// queue is empty now (a waitable port's event is then reset).
pub struct Received {
    pub buf: MessageBuf,
    pub port_context: u32,
    pub emptied: bool,
}

impl Lpc {
    /// An empty database: no port, no message, the first message id 1.
    pub const fn new() -> Self {
        Lpc {
            ports: Slots::new(),
            connects: Slots::new(),
            messages: Slots::new(),
            ids: MessageIds::new(),
            threads: Threads::new(),
        }
    }

    /// A new port of `kind` made by `creator` (see [`PortBody::new`]); none when no page is left
    /// for the pool to grow.
    pub fn create_port(
        &mut self,
        kind: PortKind,
        waitable: bool,
        creator: rtl::nt::ClientId<u32>,
        pages: &impl Pages,
    ) -> Option<PortId> {
        let (id, body) = self.ports.allocate_or_grow(0, pages).ok()?;
        *body = PortBody::new(id, kind, waitable, creator);
        Some(id)
    }

    /// The live port `id` names.
    pub fn port(&self, id: PortId) -> Option<&PortBody> {
        self.ports.get(id)
    }

    /// The port a datagram sent through `port` is queued on (NtRequestPort's), and the PortContext
    /// it carries: a connection port's own, an unconnected port's peer (itself), a client
    /// communication port's connection port (with its server communication port's context), a
    /// server communication port's client; STATUS_PORT_DISCONNECTED when the link is cut or the
    /// peer is gone.
    pub fn datagram_queue(&self, port: PortId) -> Result<(PortId, u32), NtStatus> {
        let body = self.port(port).ok_or(STATUS_INVALID_HANDLE)?;
        let peer = body.connected.and_then(|peer| self.port(peer));
        let queue = match body.kind {
            PortKind::ServerConnection => Some((port, 0)),
            PortKind::UnconnectedCommunication => body.connected.map(|queue| (queue, 0)),
            PortKind::ServerCommunication => peer.and(body.connected).map(|queue| (queue, 0)),
            PortKind::ClientCommunication => peer
                .zip(body.connection)
                .map(|(server, queue)| (queue, server.port_context)),
        };
        queue.ok_or(STATUS_PORT_DISCONNECTED)
    }

    /// The port whose queue a receive through `port` waits on (NtReplyWaitReceivePort's): a client
    /// communication port's own, every other kind's connection port; STATUS_PORT_DISCONNECTED
    /// when the link is cut.
    pub fn receive_queue(&self, port: PortId) -> Result<PortId, NtStatus> {
        let body = self.port(port).ok_or(STATUS_INVALID_HANDLE)?;
        match body.kind {
            PortKind::ClientCommunication => Ok(port),
            _ => body.connection.ok_or(STATUS_PORT_DISCONNECTED),
        }
    }

    /// Queue `message` on `queue`'s queue, last: a block of the pool holding it, its id a fresh
    /// one (and its CallbackId zero), its type and client as the caller stamped them. None queued
    /// on a closed port (STATUS_PORT_DISCONNECTED); STATUS_NO_MEMORY when no page is left for the
    /// pool to grow.
    pub fn send(
        &mut self,
        queue: PortId,
        message: &MessageBuf,
        port_context: u32,
        pages: &impl Pages,
    ) -> Result<Queued, NtStatus> {
        let body = self.ports.get(queue).ok_or(STATUS_PORT_DISCONNECTED)?;
        if body.closed {
            return Err(STATUS_PORT_DISCONNECTED);
        }
        let waitable = body.waitable;
        let (block, record) = self
            .messages
            .allocate_or_grow(0, pages)
            .map_err(|_| STATUS_NO_MEMORY)?;
        let message_id = self.ids.generate();
        *record = Message {
            next: None,
            port_context,
            buf: *message,
        };
        record.buf.header.message_id = message_id;
        record.buf.header.client_view_size = 0;
        let body = self.ports.get_mut(queue).expect("found above");
        body.queue.push(&mut self.messages, block);
        Ok(Queued {
            port: queue,
            waitable,
            message_id,
        })
    }

    /// Take the first message off `queue`'s queue for the thread at `thread`, which records its id
    /// as the one it received; its block goes back to the pool. None for an empty queue (one a
    /// close emptied after the receiver's wake) or a gone port.
    pub fn receive(
        &mut self,
        queue: PortId,
        thread: u16,
        pages: &impl Pages,
    ) -> Result<Option<Received>, NtStatus> {
        // The thread's record first: a message taken off its queue is never lost to a failure.
        self.thread_mut(thread, pages)?;
        let Some(body) = self.ports.get_mut(queue) else {
            return Ok(None);
        };
        let Some(block) = body.queue.pop(&mut self.messages) else {
            return Ok(None);
        };
        let emptied = body.queue.is_empty();
        let message = *self.messages.get(block).expect("a queued block lives");
        let freed = self.messages.free(block);
        debug_assert!(freed, "a queued block is freed once");
        let lpc = self.thread_mut(thread, pages)?;
        lpc.received_id = message.buf.header.message_id;
        lpc.received_valid = true;
        Ok(Some(Received {
            buf: message.buf,
            port_context: message.port_context,
            emptied,
        }))
    }

    /// The thread at `thread`'s LPC state, made at its first need; STATUS_NO_MEMORY when no page
    /// is left for it.
    pub fn thread_mut(
        &mut self,
        thread: u16,
        pages: &impl Pages,
    ) -> Result<&mut ThreadLpc, NtStatus> {
        self.threads
            .ensure(thread.into(), pages)
            .map_err(|_| STATUS_NO_MEMORY)?;
        Ok(self
            .threads
            .get_mut(thread.into())
            .expect("a record just made"))
    }

    /// Free every message on `port`'s queue; how many there were.
    fn empty_queue(&mut self, port: PortId) -> u32 {
        let Some(body) = self.ports.get_mut(port) else {
            return 0;
        };
        let mut freed = 0;
        while let Some(block) = body.queue.pop(&mut self.messages) {
            let done = self.messages.free(block);
            debug_assert!(done, "a queued block is freed once");
            freed += 1;
        }
        freed
    }

    /// The port's last handle closed (LpcpClosePort, the cases L2 and L3 have): a port's own queue
    /// (a connection port's, an unconnected port's, a client communication port's) is destroyed
    /// (LpcpDestroyPortQueue): its messages freed, and nothing queued on it again. Whether it had a
    /// queue to destroy (its semaphore and event are then the caller's to reset).
    pub fn close_port(&mut self, port: PortId) -> bool {
        let Some(body) = self.ports.get_mut(port) else {
            return false;
        };
        let owns_queue = matches!(
            body.kind,
            PortKind::ServerConnection
                | PortKind::UnconnectedCommunication
                | PortKind::ClientCommunication
        );
        if !owns_queue {
            return false;
        }
        body.closed = true;
        self.empty_queue(port);
        true
    }

    /// The port's object went (LpcpDeletePort): what its queue still holds is freed, and its body
    /// with it — once no communication port names it as their connection port (it is marked
    /// deleted until the last of them goes). A communication port's going drops its reference on
    /// its connection port. False for a port gone already.
    pub fn delete_port(&mut self, port: PortId) -> bool {
        self.empty_queue(port);
        let Some(body) = self.ports.get_mut(port) else {
            return false;
        };
        if body.deleted {
            return false;
        }
        if body.references > 0 {
            body.deleted = true;
            return true;
        }
        self.free_port(port);
        true
    }

    /// Free the body of `port`, which nothing names as its connection port, and drop its own
    /// reference on its connection port (a deleted one goes with its last reference).
    fn free_port(&mut self, port: PortId) {
        let Some(body) = self.ports.get(port) else {
            return;
        };
        let connection = match body.kind {
            PortKind::ServerCommunication | PortKind::ClientCommunication => body.connection,
            _ => None,
        };
        let freed = self.ports.free(port);
        debug_assert!(freed, "a live body is freed once");
        let Some(connection) = connection else {
            return;
        };
        let Some(body) = self.ports.get_mut(connection) else {
            return;
        };
        body.references -= 1;
        if body.references == 0 && body.deleted {
            self.empty_queue(connection);
            self.ports.free(connection);
        }
    }

    /// How many ports and message blocks are live.
    #[cfg(test)]
    pub fn live(&self) -> (usize, usize) {
        (self.ports.iter().count(), self.messages.iter().count())
    }
}

impl Default for Lpc {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use rtl::nt::lpc::{PortMessage, LPC_DATAGRAM};
    use rtl::nt::ClientId;

    use super::*;
    use crate::slots::{HostPages, KERNEL_PAGES};

    /// A sender's header: `data` bytes of data, `total` in all, Type 0.
    pub(crate) fn header(data: u16, total: u16) -> PortMessage {
        PortMessage {
            data_length: data,
            total_length: total,
            ..PortMessage::default()
        }
    }

    const CLIENT: ClientId<u32> = ClientId {
        unique_process: 0x24,
        unique_thread: 0x28,
    };

    /// A datagram carrying `tag` as its first data byte, stamped as NtRequestPort stamps it.
    fn datagram(tag: u8) -> MessageBuf {
        let mut buf = MessageBuf::EMPTY;
        buf.header = PortMessage {
            kind: LPC_DATAGRAM,
            client_id: CLIENT,
            message_id: 0xDEAD,
            client_view_size: 0xBEEF,
            ..header(4, 0x1C)
        };
        buf.data[0] = tag;
        buf
    }

    fn fresh() -> Lpc {
        Lpc::new()
    }

    /// A named port is its own connection port; an unnamed one its own peer too; both take
    /// Windows 2000's limits, and a datagram through either is queued on itself, a receive waits
    /// on its own queue.
    #[test]
    fn a_connection_port_and_an_unconnected_port_queue_on_themselves() {
        let mut lpc = fresh();
        let named = lpc
            .create_port(PortKind::ServerConnection, false, CLIENT, &KERNEL_PAGES)
            .unwrap();
        let unnamed = lpc
            .create_port(
                PortKind::UnconnectedCommunication,
                true,
                CLIENT,
                &KERNEL_PAGES,
            )
            .unwrap();
        let body = lpc.port(named).unwrap();
        assert_eq!((body.connection, body.connected), (Some(named), None));
        assert_eq!(body.max_message_length, 0x148);
        assert_eq!(body.max_connection_info_length, 0x104);
        assert_eq!(body.creator, CLIENT);
        let body = lpc.port(unnamed).unwrap();
        assert_eq!(
            (body.connection, body.connected),
            (Some(unnamed), Some(unnamed))
        );
        assert!(body.waitable);
        for port in [named, unnamed] {
            assert_eq!(lpc.datagram_queue(port), Ok((port, 0)));
            assert_eq!(lpc.receive_queue(port), Ok(port));
        }
        // A client port before a connection links it: cut.
        let client = lpc
            .create_port(PortKind::ClientCommunication, false, CLIENT, &KERNEL_PAGES)
            .unwrap();
        assert_eq!(lpc.datagram_queue(client), Err(STATUS_PORT_DISCONNECTED));
        assert_eq!(lpc.receive_queue(client), Ok(client));
    }

    /// Messages leave a queue in the order they were sent, each with a fresh id above the last
    /// (its CallbackId zeroed), its data and the sender's client as stamped; the receiving
    /// thread records the id; the blocks go back to the pool.
    #[test]
    fn a_queue_delivers_in_order_with_fresh_ids() {
        let mut lpc = fresh();
        let port = lpc
            .create_port(PortKind::ServerConnection, true, CLIENT, &KERNEL_PAGES)
            .unwrap();
        let mut ids = [0; 3];
        for (tag, id) in ids.iter_mut().enumerate() {
            let queued = lpc
                .send(port, &datagram(tag as u8), 0, &KERNEL_PAGES)
                .unwrap();
            assert_eq!((queued.port, queued.waitable), (port, true));
            *id = queued.message_id;
        }
        assert!(ids[0] != 0 && ids[0] < ids[1] && ids[1] < ids[2]);
        assert_eq!(lpc.port(port).unwrap().queue.len(), 3);
        for (tag, id) in ids.iter().enumerate() {
            let received = lpc.receive(port, 7, &KERNEL_PAGES).unwrap().unwrap();
            assert_eq!(received.buf.data[0], tag as u8);
            assert_eq!(received.buf.header.message_id, *id);
            assert_eq!(received.buf.header.client_view_size, 0);
            assert_eq!(received.buf.header.kind, LPC_DATAGRAM);
            assert_eq!(received.buf.header.client_id, CLIENT);
            assert_eq!(received.emptied, tag == 2);
            let thread = lpc.thread_mut(7, &KERNEL_PAGES).unwrap();
            assert_eq!(
                *thread,
                ThreadLpc {
                    received_id: *id,
                    received_valid: true
                }
            );
        }
        assert!(lpc.receive(port, 7, &KERNEL_PAGES).unwrap().is_none());
        assert_eq!(lpc.live(), (1, 0), "every block back in the pool");
    }

    /// A closed port's queue is destroyed: its messages freed, a later send refused; a receiver
    /// woken for a message the close freed finds none. The deletion frees what is left and the
    /// body; its id then names nothing.
    #[test]
    fn closing_destroys_the_queue_and_deleting_frees_the_port() {
        let mut lpc = fresh();
        let port = lpc
            .create_port(
                PortKind::UnconnectedCommunication,
                false,
                CLIENT,
                &KERNEL_PAGES,
            )
            .unwrap();
        lpc.send(port, &datagram(1), 0, &KERNEL_PAGES).unwrap();
        lpc.send(port, &datagram(2), 0, &KERNEL_PAGES).unwrap();
        assert_eq!(lpc.live(), (1, 2));
        assert!(lpc.close_port(port));
        assert_eq!(lpc.live(), (1, 0));
        assert!(lpc.receive(port, 3, &KERNEL_PAGES).unwrap().is_none());
        assert_eq!(
            lpc.send(port, &datagram(3), 0, &KERNEL_PAGES),
            Err(STATUS_PORT_DISCONNECTED)
        );
        assert!(lpc.delete_port(port));
        assert_eq!(lpc.live(), (0, 0));
        assert!(lpc.port(port).is_none());
        assert!(!lpc.delete_port(port), "deleted once");
        assert_eq!(lpc.datagram_queue(port), Err(STATUS_INVALID_HANDLE));
        // A deletion with messages still queued (no close came first) frees them too.
        let again = lpc
            .create_port(PortKind::ServerConnection, false, CLIENT, &KERNEL_PAGES)
            .unwrap();
        assert_ne!(again, port, "a reused record has a new generation");
        lpc.send(again, &datagram(4), 0, &KERNEL_PAGES).unwrap();
        assert!(lpc.delete_port(again));
        assert_eq!(lpc.live(), (0, 0));
    }

    /// No page for the pool: a port's creation fails, and so does a send (STATUS_NO_MEMORY),
    /// leaving its queue as it was.
    #[test]
    fn a_pool_without_pages_refuses() {
        static NONE: HostPages = HostPages::with_budget(0);
        let mut lpc = fresh();
        assert!(lpc
            .create_port(PortKind::ServerConnection, false, CLIENT, &NONE)
            .is_none());
        let port = lpc
            .create_port(PortKind::ServerConnection, false, CLIENT, &KERNEL_PAGES)
            .unwrap();
        assert_eq!(
            lpc.send(port, &datagram(1), 0, &NONE),
            Err(STATUS_NO_MEMORY)
        );
        assert!(lpc.port(port).unwrap().queue.is_empty());
        let queued = lpc.send(port, &datagram(1), 0, &KERNEL_PAGES).unwrap();
        assert_eq!(queued.message_id, 1, "the refused send took no id");
    }
}
