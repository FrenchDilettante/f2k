//! The port's body (LPCP_PORT_OBJECT's state): its kind, its links, its limits and its queue.

use rtl::nt::lpc::{LPC_MAX_CONNECTION_INFO_LENGTH, LPC_MAX_MESSAGE_LENGTH};
use rtl::nt::ClientId;

use super::queue::Queue;
use crate::slots::{Id, Record};

/// A port body's name: its record in the LPC database's port pool and that record's generation,
/// so a name that outlived its port (the object's, once the port went) names nothing.
pub type PortId = Id<PortBody>;

/// The four kinds of port (the port's flags' PORT_TYPE).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum PortKind {
    /// NtCreatePort with a name: clients connect to it, and its queue receives the connection
    /// requests and every message its server communication ports receive.
    ServerConnection = 1,
    /// NtCreatePort without a name: its own connection port and its own peer, a queue anyone
    /// holding a handle sends to.
    UnconnectedCommunication = 2,
    /// The server's end of a connection (NtAcceptConnectPort): it shares its connection port's
    /// queue, and carries the server's PortContext for the client.
    ServerCommunication = 3,
    /// The client's end of a connection (NtConnectPort), with its own queue.
    ClientCommunication = 4,
}

/// A port's state, which the LPC lock guards: what it is, the ports it is linked to (itself for a
/// connection port and an unconnected one), who made it, its limits and its queue.
#[derive(Clone, Copy)]
pub struct PortBody {
    pub kind: PortKind,
    /// Whether it is a WaitablePort object's (NtCreateWaitablePort): a handle to it can be waited
    /// on, and its event is set while its queue holds a message.
    pub waitable: bool,
    /// The connection port: itself for a connection port and an unconnected one.
    pub connection: Option<PortId>,
    /// The connected peer: itself for an unconnected port, the other end for a communication
    /// port, none for a connection port.
    pub connected: Option<PortId>,
    /// The client that made the port: a connection port's is its server, whose user a secure
    /// connect checks (LPCP_PORT_OBJECT's ServerProcess).
    pub creator: ClientId<u32>,
    /// The longest message it carries, its header included ([`LPC_MAX_MESSAGE_LENGTH`]): what
    /// NtConnectPort reports (a send checks the constant, the same for every port).
    pub max_message_length: u32,
    /// The longest connection information it carries ([`LPC_MAX_CONNECTION_INFO_LENGTH`]).
    pub max_connection_info_length: u32,
    /// A server communication port's PortContext (NtAcceptConnectPort's), which a message its
    /// client sends carries to the receiver; zero for every other port.
    pub port_context: u32,
    /// How many communication ports name it as their connection port: while one does, its body
    /// (its queue, its semaphore) outlives its object (Windows' reference from each).
    pub references: u32,
    /// Whether its object went while communication ports still named it: the last of them to go
    /// frees it.
    pub deleted: bool,
    /// The messages queued for its receivers (a connection port's, an unconnected one's and a
    /// client communication port's; a server communication port receives on its connection
    /// port's).
    pub queue: Queue,
    /// Whether its last handle closed (its queue destroyed: nothing is queued on it again).
    pub closed: bool,
}

impl PortBody {
    /// A record holding no port (a pool's fresh record).
    pub const fn none() -> Self {
        PortBody {
            kind: PortKind::UnconnectedCommunication,
            waitable: false,
            connection: None,
            connected: None,
            creator: ClientId {
                unique_process: 0,
                unique_thread: 0,
            },
            max_message_length: LPC_MAX_MESSAGE_LENGTH,
            max_connection_info_length: LPC_MAX_CONNECTION_INFO_LENGTH,
            queue: Queue::EMPTY,
            closed: false,
            port_context: 0,
            references: 0,
            deleted: false,
        }
    }

    /// A fresh port of `kind`, its own connection port (and its own peer, unconnected) where its
    /// kind says so: `id` is its own name. Its limits are Windows 2000's whatever its creator
    /// asked (NtCreatePort only checks the asked ones against PORT_MAXIMUM_MESSAGE_LENGTH).
    pub fn new(id: PortId, kind: PortKind, waitable: bool, creator: ClientId<u32>) -> Self {
        let (connection, connected) = match kind {
            PortKind::ServerConnection => (Some(id), None),
            PortKind::UnconnectedCommunication => (Some(id), Some(id)),
            PortKind::ServerCommunication | PortKind::ClientCommunication => (None, None),
        };
        PortBody {
            kind,
            waitable,
            connection,
            connected,
            creator,
            ..PortBody::none()
        }
    }
}

// SAFETY: writes a whole record.
unsafe impl Record for PortBody {
    unsafe fn write_fresh(at: *mut Self, _: u32) {
        // SAFETY: the caller's contract.
        unsafe { at.write(PortBody::none()) };
    }
}
