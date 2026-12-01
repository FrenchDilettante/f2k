//! Connections (NtConnectPort and the server's answer to it): the connection being made, from the
//! client's request to the server's accept or refusal and its completion.
//!
//! A client's request is an LPC_CONNECTION_REQUEST queued on the connection port, its connection
//! information as its data, and a [`Connect`] record that stands for the client's wait (Windows
//! 2000 keeps it on the client thread: LpcReplyMessage, LpcReplyMessageId). The server finds the
//! record by the request's CLIENT_ID and MessageId (NtAcceptConnectPort): a refusal answers the
//! client at once; an acceptance links a new server communication port and the client's port to
//! each other and answers the client at NtCompleteConnectPort. The client, woken, takes the
//! answer and the connection information the server left (truncated to what it offered).
//!
//! The links: a communication port names its connection port (a reference on that body: see
//! [`crate::lpc::PortBody::references`]) and its peer; a server communication port carries the
//! server's PortContext, which every message its client sends carries to the receiver.

use rtl::nt::lpc::{
    LPC_CONNECTION_REQUEST,
    LPC_MAX_CONNECTION_INFO_LENGTH,
    LPC_MAX_MESSAGE_LENGTH,
    PORT_MESSAGE_SIZE,
};
use rtl::nt::ClientId;

use super::{Lpc, MessageBuf, PortId, PortKind, Queued};
use crate::slots::{per_page, Id, KernelId, Pages, Record, Slots};
use crate::status::*;

/// The most connection information a connection carries either way (0x104 bytes).
pub const INFO: usize = LPC_MAX_CONNECTION_INFO_LENGTH as usize;

/// A connection record's name.
pub type ConnectId = Id<Connect>;

/// The connections being made: records made a page at a time and kept at their peak.
pub type Connects = Slots<Connect, KernelId<Connect>, { per_page::<Connect>() }>;

/// Where a connection stands.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ConnectState {
    /// Queued or received: the server has not answered.
    Waiting,
    /// Accepted through the server communication port named, not completed yet.
    Accepted(PortId),
    /// Refused: the client may take its answer.
    Refused,
    /// Accepted and completed: the client may take its answer.
    Completed,
}

/// A connection being made: the client (its CLIENT_ID and its thread record, whose reply
/// semaphore its wait is on), its request's message id, its port, where the connection stands,
/// and the connection information the server's answer leaves (the client's own until then).
#[derive(Clone, Copy)]
pub struct Connect {
    client: ClientId<u32>,
    thread: u16,
    message_id: u32,
    client_port: PortId,
    state: ConnectState,
    info: [u8; INFO],
    info_length: u16,
}

// SAFETY: writes a whole record.
unsafe impl Record for Connect {
    unsafe fn write_fresh(at: *mut Self, _: u32) {
        // SAFETY: the caller's contract.
        unsafe {
            at.write(Connect {
                client: ClientId {
                    unique_process: 0,
                    unique_thread: 0,
                },
                thread: 0,
                message_id: 0,
                client_port: PortId::new(0, 0),
                state: ConnectState::Refused,
                info: [0; INFO],
                info_length: 0,
            })
        };
    }
}

/// The server's answer, as the client takes it: accepted or refused, the connection information
/// the server left, and the longest message the connection carries (its port's).
#[derive(Clone, Copy)]
pub struct Outcome {
    pub accepted: bool,
    pub max_message_length: u32,
    pub info: [u8; INFO],
    pub info_length: usize,
}

impl Outcome {
    /// The connection information the server left.
    pub fn info(&self) -> &[u8] {
        &self.info[..self.info_length]
    }
}

/// `info` stored in a record (cut at [`INFO`]).
fn store(record: &mut Connect, info: &[u8]) {
    let length = info.len().min(INFO);
    record.info[..length].copy_from_slice(&info[..length]);
    record.info_length = length as u16;
}

impl Lpc {
    /// A client's connection request (NtConnectPort's queueing): `client` on its thread record
    /// `thread` asks the connection port `connection` for a connection through its new client
    /// communication port `client_port`, offering `info` (cut at the port's 0x104 bytes). Queued
    /// as an LPC_CONNECTION_REQUEST (its data the information, a fresh id); the client port names
    /// the connection port from now on. STATUS_INVALID_PORT_HANDLE for a port that is not a
    /// connection port, STATUS_PORT_DISCONNECTED for one whose last handle closed,
    /// STATUS_NO_MEMORY when no page is left.
    pub fn connect(
        &mut self,
        connection: PortId,
        client_port: PortId,
        (client, thread): (ClientId<u32>, u16),
        info: &[u8],
        pages: &impl Pages,
    ) -> Result<(Queued, ConnectId), NtStatus> {
        let body = self.port(connection).ok_or(STATUS_PORT_DISCONNECTED)?;
        if body.kind != PortKind::ServerConnection {
            return Err(STATUS_INVALID_PORT_HANDLE);
        }
        let length = info.len().min(body.max_connection_info_length as usize);
        let mut message = MessageBuf::EMPTY;
        message.header.kind = LPC_CONNECTION_REQUEST;
        message.header.data_length = length as u16;
        message.header.total_length = (length + PORT_MESSAGE_SIZE) as u16;
        message.header.client_id = client;
        message.data[..length].copy_from_slice(&info[..length]);
        let (id, record) = self
            .connects
            .allocate_or_grow(0, pages)
            .map_err(|_| STATUS_NO_MEMORY)?;
        *record = Connect {
            client,
            thread,
            message_id: 0,
            client_port,
            state: ConnectState::Waiting,
            info: [0; INFO],
            info_length: 0,
        };
        store(record, &info[..length]);
        let queued = match self.send(connection, &message, 0, pages) {
            Ok(queued) => queued,
            Err(status) => {
                self.connects.free(id);
                return Err(status);
            }
        };
        self.connects.get_mut(id).expect("made above").message_id = queued.message_id;
        if let Some(port) = self.ports.get_mut(client_port) {
            port.connection = Some(connection);
            let body = self.ports.get_mut(connection).expect("found above");
            body.references += 1;
        }
        Ok((queued, id))
    }

    /// The connection whose request the server names (NtAcceptConnectPort's look-up): `client`'s
    /// request `message_id`, not answered yet; STATUS_REPLY_MESSAGE_MISMATCH otherwise.
    pub fn waiting_connect(
        &self,
        client: ClientId<u32>,
        message_id: u32,
    ) -> Result<ConnectId, NtStatus> {
        self.connects
            .iter()
            .find(|(_, record)| {
                record.state == ConnectState::Waiting
                    && record.client == client
                    && record.message_id == message_id
            })
            .map(|(id, _)| id)
            .ok_or(STATUS_REPLY_MESSAGE_MISMATCH)
    }

    /// Refuse the waiting connection `connect`, leaving `info` for the client: the client's
    /// thread record, whose wait is the caller's to end. None for a connection no longer waiting.
    pub fn refuse(&mut self, connect: ConnectId, info: &[u8]) -> Option<u16> {
        let record = self.connects.get_mut(connect)?;
        if record.state != ConnectState::Waiting {
            return None;
        }
        record.state = ConnectState::Refused;
        store(record, info);
        Some(record.thread)
    }

    /// Accept the waiting connection `connect` through the new server communication port
    /// `server` carrying `context`, leaving `info` for the client: the two communication ports
    /// linked to each other, the server's to the client's connection port. The client waits on
    /// until the completion. STATUS_REPLY_MESSAGE_MISMATCH for a connection no longer waiting
    /// (its client gave up), STATUS_PORT_DISCONNECTED when its client port is gone.
    pub fn accept(
        &mut self,
        connect: ConnectId,
        server: PortId,
        context: u32,
        info: &[u8],
    ) -> Result<(), NtStatus> {
        let record = self
            .connects
            .get(connect)
            .filter(|record| record.state == ConnectState::Waiting)
            .ok_or(STATUS_REPLY_MESSAGE_MISMATCH)?;
        let client_port = record.client_port;
        let connection = self
            .port(client_port)
            .and_then(|body| body.connection)
            .ok_or(STATUS_PORT_DISCONNECTED)?;
        let body = self.ports.get_mut(server).ok_or(STATUS_INVALID_HANDLE)?;
        debug_assert_eq!(body.kind, PortKind::ServerCommunication);
        body.connection = Some(connection);
        body.connected = Some(client_port);
        body.port_context = context;
        self.ports
            .get_mut(connection)
            .expect("a client port's connection port lives")
            .references += 1;
        self.ports
            .get_mut(client_port)
            .expect("found above")
            .connected = Some(server);
        let record = self.connects.get_mut(connect).expect("found above");
        record.state = ConnectState::Accepted(server);
        store(record, info);
        Ok(())
    }

    /// Complete the connection accepted through `server` (NtCompleteConnectPort): the client's
    /// thread record, whose wait is the caller's to end. STATUS_INVALID_PORT_HANDLE for a port that
    /// is not a server communication port; STATUS_INVALID_PARAMETER when no client waits on it
    /// (completed already, or given up).
    pub fn complete(&mut self, server: PortId) -> Result<u16, NtStatus> {
        let body = self.port(server).ok_or(STATUS_INVALID_HANDLE)?;
        if body.kind != PortKind::ServerCommunication {
            return Err(STATUS_INVALID_PORT_HANDLE);
        }
        let record = self
            .connects
            .iter_mut()
            .find(|(_, record)| record.state == ConnectState::Accepted(server))
            .map(|(_, record)| record)
            .ok_or(STATUS_INVALID_PARAMETER)?;
        record.state = ConnectState::Completed;
        Ok(record.thread)
    }

    /// The connection accepted through `server` is not completed after all (the accept's handle
    /// could not be made, or the server port went first): its client is refused, its port cut from
    /// the server's. The client's thread record, whose wait is the caller's to end; none when no
    /// client waits on `server`.
    pub fn withdraw(&mut self, server: PortId) -> Option<u16> {
        let record = self
            .connects
            .iter_mut()
            .find(|(_, record)| record.state == ConnectState::Accepted(server))
            .map(|(_, record)| record)?;
        record.state = ConnectState::Refused;
        let (thread, client_port) = (record.thread, record.client_port);
        if let Some(body) = self.ports.get_mut(client_port) {
            body.connected = None;
        }
        Some(thread)
    }

    /// The server's answer to `connect`, once there is one: the record goes with it. None while
    /// the server has not answered (or has accepted without completing).
    pub fn outcome(&mut self, connect: ConnectId) -> Option<Outcome> {
        let record = self.connects.get(connect)?;
        let accepted = match record.state {
            ConnectState::Completed => true,
            ConnectState::Refused => false,
            ConnectState::Waiting | ConnectState::Accepted(_) => return None,
        };
        let max_message_length = self
            .port(record.client_port)
            .map_or(LPC_MAX_MESSAGE_LENGTH, |body| body.max_message_length);
        let outcome = Outcome {
            accepted,
            max_message_length,
            info: record.info,
            info_length: usize::from(record.info_length),
        };
        self.connects.free(connect);
        Some(outcome)
    }

    /// The client gives up on `connect` (its wait ended by its termination): the record goes, so
    /// an accept finds nothing (STATUS_REPLY_MESSAGE_MISMATCH) and a completion nothing to wake.
    pub fn abandon(&mut self, connect: ConnectId) {
        self.connects.free(connect);
    }

    /// How many connections are being made.
    #[cfg(test)]
    pub fn connecting(&self) -> usize {
        self.connects.iter().count()
    }
}

#[cfg(test)]
mod tests {
    use rtl::nt::lpc::LPC_DATAGRAM;

    use super::*;
    use crate::slots::KERNEL_PAGES;

    const SERVER: ClientId<u32> = ClientId {
        unique_process: 0x10,
        unique_thread: 0x14,
    };
    const CLIENT: ClientId<u32> = ClientId {
        unique_process: 0x24,
        unique_thread: 0x28,
    };
    /// The client's thread record.
    const THREAD: u16 = 9;

    fn port(lpc: &mut Lpc, kind: PortKind, creator: ClientId<u32>) -> PortId {
        lpc.create_port(kind, false, creator, &KERNEL_PAGES)
            .unwrap()
    }

    /// A connection port and a client's request on it: the client port, the request's id, the
    /// connection.
    fn requested(lpc: &mut Lpc, info: &[u8]) -> (PortId, PortId, u32, ConnectId) {
        let connection = port(lpc, PortKind::ServerConnection, SERVER);
        let client = port(lpc, PortKind::ClientCommunication, CLIENT);
        let (queued, connect) = lpc
            .connect(connection, client, (CLIENT, THREAD), info, &KERNEL_PAGES)
            .unwrap();
        assert_eq!(queued.port, connection);
        (connection, client, queued.message_id, connect)
    }

    /// A datagram of `tag`, stamped by `sender`.
    fn datagram(tag: u8, sender: ClientId<u32>) -> MessageBuf {
        let mut buf = MessageBuf::EMPTY;
        buf.header.kind = LPC_DATAGRAM;
        buf.header.client_id = sender;
        buf.header.data_length = 1;
        buf.header.total_length = 0x19;
        buf.data[0] = tag;
        buf
    }

    /// The request is an LPC_CONNECTION_REQUEST on the connection port: the information as its
    /// data, the client's CLIENT_ID, a fresh id. Its record is found by that id and client alone.
    #[test]
    fn a_request_is_queued_on_the_connection_port() {
        let mut lpc = Lpc::new();
        let (connection, client, id, connect) = requested(&mut lpc, b"hello");
        let received = lpc.receive(connection, 1, &KERNEL_PAGES).unwrap().unwrap();
        let header = received.buf.header;
        assert_eq!(header.kind, LPC_CONNECTION_REQUEST);
        assert_eq!((header.data_length, header.total_length), (5, 5 + 0x18));
        assert_eq!((header.client_id, header.message_id), (CLIENT, id));
        assert_eq!(&received.buf.data[..5], b"hello");
        assert_eq!(received.port_context, 0);
        assert_eq!(lpc.port(client).unwrap().connection, Some(connection));
        assert_eq!(lpc.port(connection).unwrap().references, 1);
        assert_eq!(lpc.waiting_connect(CLIENT, id), Ok(connect));
        assert_eq!(
            lpc.waiting_connect(CLIENT, id + 1),
            Err(STATUS_REPLY_MESSAGE_MISMATCH)
        );
        assert_eq!(
            lpc.waiting_connect(SERVER, id),
            Err(STATUS_REPLY_MESSAGE_MISMATCH)
        );
        assert!(lpc.outcome(connect).is_none(), "no answer yet");
    }

    /// Information past the port's 0x104 bytes is cut there.
    #[test]
    fn the_information_is_cut_at_the_ports_maximum() {
        let mut lpc = Lpc::new();
        let (connection, ..) = requested(&mut lpc, &[7; 300]);
        let received = lpc.receive(connection, 1, &KERNEL_PAGES).unwrap().unwrap();
        assert_eq!(received.buf.header.data_length, 0x104);
        assert_eq!(received.buf.header.total_length, 0x104 + 0x18);
    }

    /// A refusal answers the client at once with the server's information; the record goes with
    /// the answer, and a second refusal or an accept finds nothing.
    #[test]
    fn a_refusal_answers_the_client_with_the_servers_information() {
        let mut lpc = Lpc::new();
        let (_, _, id, connect) = requested(&mut lpc, b"hello");
        assert_eq!(lpc.refuse(connect, b"nope!"), Some(THREAD));
        assert_eq!(lpc.refuse(connect, b"again"), None);
        assert_eq!(
            lpc.waiting_connect(CLIENT, id),
            Err(STATUS_REPLY_MESSAGE_MISMATCH)
        );
        let outcome = lpc.outcome(connect).unwrap();
        assert!(!outcome.accepted);
        assert_eq!(outcome.info(), b"nope!");
        assert_eq!(lpc.connecting(), 0);
    }

    /// An accept links the two communication ports and waits for its completion; the completion
    /// answers the client; a second completion finds no client; a connection port is not a
    /// server communication port. Datagrams then go both ways: the client's to the connection
    /// port's queue with the server's PortContext, the server's to the client port's queue.
    #[test]
    fn an_accept_links_the_ports_and_the_completion_answers() {
        let mut lpc = Lpc::new();
        let (connection, client, id, connect) = requested(&mut lpc, b"hello");
        let server = port(&mut lpc, PortKind::ServerCommunication, SERVER);
        assert_eq!(lpc.complete(server), Err(STATUS_INVALID_PARAMETER));
        lpc.accept(connect, server, 0x1234, b"welcome").unwrap();
        assert_eq!(
            lpc.accept(connect, server, 0, b""),
            Err(STATUS_REPLY_MESSAGE_MISMATCH),
            "answered already"
        );
        assert_eq!(
            lpc.waiting_connect(CLIENT, id),
            Err(STATUS_REPLY_MESSAGE_MISMATCH)
        );
        let body = *lpc.port(server).unwrap();
        assert_eq!(
            (body.connection, body.connected),
            (Some(connection), Some(client))
        );
        assert_eq!(body.port_context, 0x1234);
        assert_eq!(lpc.port(client).unwrap().connected, Some(server));
        assert_eq!(lpc.port(connection).unwrap().references, 2);
        assert!(lpc.outcome(connect).is_none(), "not completed");
        assert_eq!(lpc.complete(connection), Err(STATUS_INVALID_PORT_HANDLE));
        assert_eq!(lpc.complete(server), Ok(THREAD));
        assert_eq!(lpc.complete(server), Err(STATUS_INVALID_PARAMETER));
        let outcome = lpc.outcome(connect).unwrap();
        assert!(outcome.accepted);
        assert_eq!(outcome.info(), b"welcome");
        assert_eq!(outcome.max_message_length, 0x148);
        // The client's datagram: on the connection port's queue, with the server's context.
        assert_eq!(lpc.datagram_queue(client), Ok((connection, 0x1234)));
        assert_eq!(lpc.receive_queue(server), Ok(connection));
        lpc.receive(connection, 1, &KERNEL_PAGES).unwrap();
        let (queue, context) = lpc.datagram_queue(client).unwrap();
        lpc.send(queue, &datagram(1, CLIENT), context, &KERNEL_PAGES)
            .unwrap();
        let received = lpc.receive(connection, 1, &KERNEL_PAGES).unwrap().unwrap();
        assert_eq!((received.buf.data[0], received.port_context), (1, 0x1234));
        // The server's: on the client port's own queue.
        assert_eq!(lpc.datagram_queue(server), Ok((client, 0)));
        assert_eq!(lpc.receive_queue(client), Ok(client));
        lpc.send(client, &datagram(2, SERVER), 0, &KERNEL_PAGES)
            .unwrap();
        let received = lpc.receive(client, THREAD, &KERNEL_PAGES).unwrap().unwrap();
        assert_eq!(
            (received.buf.data[0], received.buf.header.client_id),
            (2, SERVER)
        );
    }

    /// An accept whose handle failed, or whose server port went before the completion, refuses
    /// the client after all and cuts its port; a client that gave up leaves nothing to accept.
    #[test]
    fn a_withdrawn_accept_refuses_and_a_given_up_client_is_not_found() {
        let mut lpc = Lpc::new();
        let (_, client, _, connect) = requested(&mut lpc, b"hello");
        let server = port(&mut lpc, PortKind::ServerCommunication, SERVER);
        lpc.accept(connect, server, 0, b"").unwrap();
        assert_eq!(lpc.withdraw(server), Some(THREAD));
        assert_eq!(lpc.withdraw(server), None);
        assert_eq!(lpc.datagram_queue(client), Err(STATUS_PORT_DISCONNECTED));
        assert!(!lpc.outcome(connect).unwrap().accepted);
        let mut lpc = Lpc::new();
        let (_, _, id, connect) = requested(&mut lpc, b"hello");
        lpc.abandon(connect);
        assert_eq!(
            lpc.waiting_connect(CLIENT, id),
            Err(STATUS_REPLY_MESSAGE_MISMATCH)
        );
        assert!(lpc.outcome(connect).is_none());
    }

    /// A connection port's object may go while communication ports name it: its body stays (a
    /// server port receives on its queue) until the last of them goes; a datagram to a port whose
    /// peer went is disconnected.
    #[test]
    fn a_connection_port_outlives_its_object_while_ports_name_it() {
        let mut lpc = Lpc::new();
        let (connection, client, _, connect) = requested(&mut lpc, b"hello");
        let server = port(&mut lpc, PortKind::ServerCommunication, SERVER);
        lpc.accept(connect, server, 0, b"").unwrap();
        lpc.complete(server).unwrap();
        lpc.outcome(connect).unwrap();
        lpc.receive(connection, 1, &KERNEL_PAGES).unwrap();
        assert!(lpc.close_port(connection));
        assert!(lpc.delete_port(connection));
        assert!(!lpc.delete_port(connection), "deleted once");
        assert!(lpc.port(connection).unwrap().deleted, "kept for its ports");
        assert_eq!(lpc.receive_queue(server), Ok(connection));
        assert!(lpc.delete_port(server));
        assert_eq!(lpc.datagram_queue(client), Err(STATUS_PORT_DISCONNECTED));
        assert!(
            lpc.port(connection).is_some(),
            "the client port names it still"
        );
        assert!(lpc.delete_port(client));
        assert_eq!(
            lpc.live(),
            (0, 0),
            "the last port freed the connection port"
        );
    }

    /// A request on a port that is not a connection port, or on one whose last handle closed, is
    /// refused, and leaves nothing behind.
    #[test]
    fn a_request_needs_an_open_connection_port() {
        let mut lpc = Lpc::new();
        let unconnected = port(&mut lpc, PortKind::UnconnectedCommunication, SERVER);
        let client = port(&mut lpc, PortKind::ClientCommunication, CLIENT);
        let refused = lpc.connect(unconnected, client, (CLIENT, THREAD), b"", &KERNEL_PAGES);
        assert_eq!(refused.err(), Some(STATUS_INVALID_PORT_HANDLE));
        let connection = port(&mut lpc, PortKind::ServerConnection, SERVER);
        lpc.close_port(connection);
        let refused = lpc.connect(connection, client, (CLIENT, THREAD), b"", &KERNEL_PAGES);
        assert_eq!(refused.err(), Some(STATUS_PORT_DISCONNECTED));
        assert_eq!(lpc.connecting(), 0);
        assert_eq!(lpc.port(connection).unwrap().references, 0);
    }
}
