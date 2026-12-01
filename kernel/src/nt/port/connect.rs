//! The connection services: NtConnectPort, NtSecureConnectPort, NtListenPort, NtAcceptConnectPort
//! and NtCompleteConnectPort. The connection itself is [`crate::lpc`]'s (see its `connect` notes);
//! this is the services' edge, in Windows 2000's order.
//!
//! - **NtConnectPort**(PortHandle, PortName, SecurityQos, ClientView, ServerView, MaxMessageLength,
//!   ConnectionInformation, ConnectionInformationLength) is NtSecureConnectPort without a
//!   RequiredServerSid.
//! - **NtSecureConnectPort**(…, ClientView, RequiredServerSid, ServerView, …): PortHandle probed,
//!   the name (a UNICODE_STRING) and the SECURITY_QUALITY_OF_SERVICE read (a null one faults); a
//!   ClientView or a ServerView is STATUS_NOT_IMPLEMENTED (the views are the LPC plan's L6);
//!   ConnectionInformationLength read (none: no information), the information read, cut at the
//!   port's 0x104 bytes; RequiredServerSid captured. The name is looked up from the root, case
//!   sensitively (STATUS_OBJECT_NAME_NOT_FOUND; STATUS_OBJECT_TYPE_MISMATCH for an object that is
//!   not a port), the port's descriptor checked for PORT_CONNECT. With a RequiredServerSid, the
//!   connection port's server process's token user must be it, else STATUS_SERVER_SID_MISMATCH,
//!   checked before the request is queued (the server never sees it). Then the client port is made,
//!   the request queued, and the caller waits for the answer. Either way the information the server
//!   left is copied back (no more than was offered) with its length; a refusal is
//!   STATUS_PORT_CONNECTION_REFUSED; an acceptance gives the client port's handle (PORT_ALL_ACCESS)
//!   and MaxMessageLength 0x148.
//! - **NtListenPort**(PortHandle, ConnectionRequest): NtReplyWaitReceivePort until a connection
//!   request comes; the other messages it takes on the way are dropped.
//! - **NtAcceptConnectPort**(PortHandle, PortContext, ConnectionRequest, AcceptConnection,
//!   ServerView, ClientView): the request's header read and its information (DataLength's bytes,
//!   cut at 0x104) as the answer to leave; a view is STATUS_NOT_IMPLEMENTED; the request's client
//!   thread must exist (STATUS_INVALID_CID) and wait on that MessageId
//!   (STATUS_REPLY_MESSAGE_MISMATCH). A refusal answers the client at once (STATUS_SUCCESS, no
//!   handle written). An acceptance makes the server communication port with PortContext, links it
//!   to the client's, and gives its handle (PORT_ALL_ACCESS); the client waits on.
//! - **NtCompleteConnectPort**(PortHandle): the accepted client wakes. A port that is not a server
//!   communication port is STATUS_INVALID_PORT_HANDLE; one no client waits on (completed already)
//!   STATUS_INVALID_PARAMETER.

use super::super::call::{Handle, NtCall, NtResult, UserAddr, UserPtr};

#[cfg(target_arch = "x86")]
mod services {
    use rtl::nt::access::{PORT_ALL_ACCESS, PORT_CONNECT};
    use rtl::nt::lpc::{LPC_CONNECTION_REQUEST, PORT_MESSAGE_SIZE};
    use rtl::nt::{ClientId, UnicodeString};
    use rtl::pod::Pod;

    use super::super::super::attributes::Name;
    use super::super::super::call::calling_process;
    use super::super::super::capture::read_sid;
    use super::super::super::named::deliver;
    use super::super::services::{read_header, reference_port};
    use super::*;
    use crate::lpc::{self, Connected, MessageBuf, PortId, PortKind, Receive, INFO};
    use crate::ob::{self, Lookup, ObjectId, ObjectType};
    use crate::status::*;

    /// SECURITY_QUALITY_OF_SERVICE's size: what NtConnectPort reads (and keeps for L8's
    /// impersonation).
    const QOS_SIZE: usize = 12;

    /// The user SID of the token of the process `creator` names (a connection port's server);
    /// none when the process is gone.
    fn server_user(creator: ClientId<u32>) -> Option<crate::se::SidBytes> {
        let process = crate::process::cid::lookup(creator.unique_process)?.process()?;
        let process = ob::reference(process)?;
        let token = ob::reference_process_token(process.id())?;
        ob::locked(|directory| directory.token(token.id()).map(|body| body.user))
    }

    /// A new port of `kind` and its object, unpublished (the object's creator's reference the
    /// caller's): the body freed again when the object cannot be made.
    fn new_port(call: &mut NtCall, kind: PortKind) -> Result<(PortId, ObjectId), NtStatus> {
        let port = lpc::create_port(call.passive(), kind, false)?;
        match ob::locked(|directory| directory.create_port(port, false)) {
            Some(object) => Ok((port, object)),
            None => {
                lpc::delete_port(port);
                Err(STATUS_INSUFFICIENT_RESOURCES)
            }
        }
    }

    /// The connection port the absolute name `path` names, referenced, the handle-less open
    /// checked for PORT_CONNECT; and its LPC body.
    fn connection_port(path: &mut Name) -> Result<(ob::ObRef, PortId), NtStatus> {
        let lookup = Lookup {
            case_insensitive: false,
            open_link: false,
        };
        let reference = ob::reference_by_path(None, path, lookup)?;
        let id = reference.id();
        if !matches!(id.kind, ObjectType::Port | ObjectType::WaitablePort) {
            return Err(STATUS_OBJECT_TYPE_MISMATCH);
        }
        ob::grant::grant_handle(calling_process(), id, PORT_CONNECT, false)?;
        ob::security::take_pending();
        let port = ob::locked(|directory| directory.port_of(id)).ok_or(STATUS_INVALID_HANDLE)?;
        Ok((reference, port))
    }

    /// NtConnectPort: see the module notes.
    #[allow(clippy::too_many_arguments)]
    pub fn connect_port(
        call: &mut NtCall,
        slot: UserPtr<u32>,
        name: UserAddr,
        qos: UserAddr,
        client_view: UserAddr,
        server_view: UserAddr,
        max_message: UserPtr<u32>,
        info: UserAddr,
        info_length: UserPtr<u32>,
    ) -> NtResult {
        let views = (client_view, server_view);
        let out = (max_message, info, info_length);
        secure_connect(call, slot, name, qos, views, UserAddr(0), out)
    }

    /// NtSecureConnectPort: see the module notes.
    #[allow(clippy::too_many_arguments)]
    pub fn secure_connect_port(
        call: &mut NtCall,
        slot: UserPtr<u32>,
        name: UserAddr,
        qos: UserAddr,
        client_view: UserAddr,
        required_sid: UserAddr,
        server_view: UserAddr,
        max_message: UserPtr<u32>,
        info: UserAddr,
        info_length: UserPtr<u32>,
    ) -> NtResult {
        let views = (client_view, server_view);
        let out = (max_message, info, info_length);
        secure_connect(call, slot, name, qos, views, required_sid, out)
    }

    /// The connect both services share: see the module notes.
    fn secure_connect(
        call: &mut NtCall,
        slot: UserPtr<u32>,
        name: UserAddr,
        qos: UserAddr,
        (client_view, server_view): (UserAddr, UserAddr),
        required_sid: UserAddr,
        (max_message, info, info_length): (UserPtr<u32>, UserAddr, UserPtr<u32>),
    ) -> NtResult {
        slot.addr().probe(4)?;
        let string = name.cast::<UnicodeString<u32>>().read()?;
        let mut path = Name::new();
        let units = path
            .try_extend_default(usize::from(string.length) / 2)
            .map_err(|_| STATUS_NAME_TOO_LONG)?;
        UserAddr(string.buffer).read_units(units)?;
        let mut quality = [0u8; QOS_SIZE];
        qos.read(&mut quality)?;
        if !client_view.is_null() || !server_view.is_null() {
            return Err(STATUS_NOT_IMPLEMENTED);
        }
        if !max_message.is_null() {
            max_message.addr().probe(4)?;
        }
        let offered = match info_length.is_null() {
            true => 0,
            false => info_length.read()? as usize,
        };
        let mut offer = [0u8; INFO];
        let offered = offered.min(INFO);
        if !info.is_null() {
            info.read(&mut offer[..offered])?;
        }
        let required = read_sid(required_sid)?;
        let (connection_ref, connection) = connection_port(&mut path)?;
        if let Some(required) = required {
            let creator = lpc::creator(call.passive(), connection).ok_or(STATUS_INVALID_HANDLE)?;
            let user = server_user(creator);
            lpc::check_server_sid(
                required.as_slice(),
                user.as_ref().map(|user| user.as_slice()),
            )?;
        }
        let (client, object) = new_port(call, PortKind::ClientCommunication)?;
        let connected = lpc::connect(call.passive(), connection, client, &offer[..offered]);
        drop(connection_ref);
        let outcome = match connected {
            Ok(Connected::Answer(outcome)) => outcome,
            Ok(Connected::Woken(status)) => {
                ob::release(object);
                return Ok(status);
            }
            Err(status) => {
                ob::release(object);
                return Err(status);
            }
        };
        let returned = outcome.info_length.min(offered);
        let copied = (|| -> Result<(), NtStatus> {
            if !info.is_null() {
                info.write(&outcome.info()[..returned])?;
            }
            info_length.write_optional(returned as u32)?;
            Ok(())
        })();
        if !outcome.accepted {
            ob::release(object);
            copied?;
            return Err(STATUS_PORT_CONNECTION_REFUSED);
        }
        let Some(handle) = ob::publish(calling_process(), object, PORT_ALL_ACCESS, false) else {
            return Err(STATUS_INSUFFICIENT_RESOURCES);
        };
        let handle = handle.get();
        if let Err(status) = copied.and_then(|()| {
            max_message
                .write_optional(outcome.max_message_length)
                .map_err(NtStatus::from)
        }) {
            calling_process().close_handle(handle);
            return Err(status);
        }
        deliver(slot, handle, STATUS_SUCCESS)
    }

    /// NtListenPort: see the module notes.
    pub fn listen_port(call: &mut NtCall, handle: Handle, request: UserAddr) -> NtResult {
        request.probe(PORT_MESSAGE_SIZE as u32)?;
        let (reference, port) = reference_port(handle, 0)?;
        let received = loop {
            match lpc::receive(call.passive(), port, None)? {
                Receive::Woken(status) => return Ok(status),
                Receive::Message(received)
                    if received.buf.header.message_type() == LPC_CONNECTION_REQUEST =>
                {
                    break received;
                }
                // Anything else is taken off the queue and dropped.
                Receive::Message(_) => {}
            }
        };
        drop(reference);
        request.write(received.buf.header.as_bytes())?;
        request
            .offset(PORT_MESSAGE_SIZE as u32)
            .write(received.buf.moved())?;
        Ok(STATUS_SUCCESS)
    }

    /// NtAcceptConnectPort: see the module notes.
    pub fn accept_connect_port(
        call: &mut NtCall,
        slot: UserPtr<u32>,
        context: u32,
        request: UserAddr,
        accept: bool,
        server_view: UserAddr,
        client_view: UserAddr,
    ) -> NtResult {
        slot.addr().probe(4)?;
        let header = read_header(request)?;
        let mut answer = MessageBuf::EMPTY;
        let length = usize::from(header.data_length).min(INFO);
        request
            .offset(PORT_MESSAGE_SIZE as u32)
            .read(&mut answer.data[..length])?;
        let answer = &answer.data[..length];
        if !server_view.is_null() || !client_view.is_null() {
            return Err(STATUS_NOT_IMPLEMENTED);
        }
        let client = header.client_id;
        let id = header.message_id;
        if ob::locked(|directory| directory.thread_by_id(client.unique_thread)).is_none() {
            return Err(STATUS_INVALID_CID);
        }
        if !accept {
            lpc::refuse(call.passive(), client, id, answer)?;
            return Ok(STATUS_SUCCESS);
        }
        lpc::check_waiting(call.passive(), client, id)?;
        let (server, object) = new_port(call, PortKind::ServerCommunication)?;
        if let Err(status) = lpc::accept(call.passive(), (client, id), server, context, answer) {
            ob::release(object);
            return Err(status);
        }
        // A handle that cannot be made takes the port with it, and its going refuses the client.
        let handle = ob::publish(calling_process(), object, PORT_ALL_ACCESS, false)
            .ok_or(STATUS_INSUFFICIENT_RESOURCES)?;
        deliver(slot, handle.get(), STATUS_SUCCESS)
    }

    /// NtCompleteConnectPort: see the module notes.
    pub fn complete_connect_port(call: &mut NtCall, handle: Handle) -> NtResult {
        let (reference, port) = reference_port(handle, 0)?;
        lpc::complete(call.passive(), port)?;
        drop(reference);
        Ok(STATUS_SUCCESS)
    }
}

#[cfg(target_arch = "x86")]
pub use self::services::*;

/// The host builds' stand-ins (see [`unserved`]).
#[cfg(not(target_arch = "x86"))]
mod services {
    use super::*;

    unserved! {
        connect_port(UserPtr<u32>, UserAddr, UserAddr, UserAddr, UserAddr, UserPtr<u32>, UserAddr,
            UserPtr<u32>);
        secure_connect_port(UserPtr<u32>, UserAddr, UserAddr, UserAddr, UserAddr, UserAddr,
            UserPtr<u32>, UserAddr, UserPtr<u32>);
        listen_port(Handle, UserAddr);
        accept_connect_port(UserPtr<u32>, u32, UserAddr, bool, UserAddr, UserAddr);
        complete_connect_port(Handle);
    }
}

#[cfg(not(target_arch = "x86"))]
pub use self::services::*;
