//! The LPC port services: NtCreatePort, NtCreateWaitablePort, NtRequestPort, NtReplyWaitReceivePort
//! and its Ex form (their receive half), and NtQueryInformationPort. The ports and their queues
//! are [`crate::lpc`]'s; this is the services' edge: the caller's arguments captured and checked
//! in Windows 2000's order, the port's handle referenced, the message copied in before the LPC
//! lock is taken and out after it is let go.
//!
//! - **NtCreatePort**(PortHandle, ObjectAttributes, MaxConnectionInfoLength, MaxMessageLength,
//!   MaxPoolUsage): the attributes read (a fault is STATUS_ACCESS_VIOLATION, a null pointer
//!   included); MaxConnectionInfoLength past PORT_MAXIMUM_MESSAGE_LENGTH (256) is
//!   STATUS_INVALID_PARAMETER_3, MaxMessageLength past it STATUS_INVALID_PARAMETER_4; MaxPoolUsage
//!   is ignored. An ObjectName makes a server connection port named in the namespace (the shared
//!   create's rules: STATUS_OBJECT_NAME_COLLISION for a name taken); none an unconnected
//!   communication port. The handle grants PORT_ALL_ACCESS. Whatever was asked, the port carries
//!   messages of 0x148 bytes and connection information of 0x104 ([`check_create`]).
//! - **NtCreateWaitablePort**: the same, a WaitablePort object, whose handle a wait takes: its
//!   event is set while its queue holds a message.
//! - **NtRequestPort**(PortHandle, RequestMessage): a datagram. The header read; a Type other than
//!   0 is STATUS_INVALID_PARAMETER, and so is DataLength + 0x18 past TotalLength; the handle; a
//!   TotalLength past the port's 0x148 is STATUS_PORT_MESSAGE_TOO_LONG; the data copied (DataLength
//!   rounded up to a dword); then the message is LPC_DATAGRAM, stamped with the caller's CLIENT_ID
//!   and a fresh id, and queued.
//! - **NtReplyWaitReceivePort**(PortHandle, PortContext, ReplyMessage, ReceiveMessage) and **Ex**
//!   (…, Timeout): the next message on the port's receive queue, waited for (WrLpcReceive; the Ex
//!   form's timeout ends the wait with STATUS_TIMEOUT, the message untouched): its header and data
//!   into ReceiveMessage, the PortContext of the port it came through into PortContext. A reply is
//!   requests' (the LPC plan's L4): until then a ReplyMessage is STATUS_NOT_IMPLEMENTED.
//! - **NtQueryInformationPort**(PortHandle, Class, Information, Length, ReturnLength): Windows 2000
//!   answers no class: the buffer and ReturnLength probed, the handle referenced (any port's, for
//!   GENERIC_READ), STATUS_SUCCESS and nothing written; no handle is STATUS_INVALID_INFO_CLASS
//!   ([`query_answer`]).
//!
//! The connection services are [`connect`]'s.

mod connect;

use rtl::nt::lpc::PORT_MAXIMUM_MESSAGE_LENGTH;

use super::call::{Handle, NtCall, NtResult, UserAddr, UserPtr};
use crate::status::*;

/// NtCreatePort's own checks, after the attributes are read: the asked lengths against
/// PORT_MAXIMUM_MESSAGE_LENGTH, MaxConnectionInfoLength first.
pub fn check_create(max_connection_info: u32, max_message: u32) -> Result<(), NtStatus> {
    if max_connection_info > PORT_MAXIMUM_MESSAGE_LENGTH {
        return Err(STATUS_INVALID_PARAMETER_3);
    }
    if max_message > PORT_MAXIMUM_MESSAGE_LENGTH {
        return Err(STATUS_INVALID_PARAMETER_4);
    }
    Ok(())
}

/// NtQueryInformationPort's answer once its arguments are probed: STATUS_SUCCESS with nothing
/// written for a handle (which the caller referenced), STATUS_INVALID_INFO_CLASS without one.
pub fn query_answer(handle: u32) -> NtResult {
    match handle {
        0 => Err(STATUS_INVALID_INFO_CLASS),
        _ => Ok(STATUS_SUCCESS),
    }
}

#[cfg(target_arch = "x86")]
mod services {
    use rtl::nt::access::GENERIC_READ;
    use rtl::nt::lpc::{PortMessage, LPC_MAX_MESSAGE_LENGTH, PORT_MESSAGE_SIZE};
    use rtl::nt::ObjectAttributes;
    use rtl::pod::Pod;

    use super::super::sync;
    use super::*;
    use crate::lpc::{self, MessageBuf, PortId, PortKind, Receive};
    use crate::ob::{self, ObjectType};

    /// The header of the message at `at` (PORT_MESSAGE), read whole.
    pub(super) fn read_header(at: UserAddr) -> Result<PortMessage, NtStatus> {
        Ok(at.cast::<PortMessage>().read()?)
    }

    /// The port `handle` names (a Port's or a WaitablePort's, as LpcpReferencePortObject takes
    /// either), referenced for the call, its handle granting `needed` (mapped as the port types
    /// map it); and its LPC body.
    pub(super) fn reference_port(
        handle: Handle,
        needed: u32,
    ) -> Result<(ob::ObRef, PortId), NtStatus> {
        let reference = match sync::object_needing(handle.raw(), ObjectType::Port, needed) {
            Err(STATUS_OBJECT_TYPE_MISMATCH) => {
                sync::object_needing(handle.raw(), ObjectType::WaitablePort, needed)?
            }
            other => other?,
        };
        let port = ob::locked(|directory| directory.port_of(reference.id()))
            .ok_or(STATUS_INVALID_HANDLE)?;
        Ok((reference, port))
    }

    /// The create both services share (LpcpCreatePort): see the module notes.
    fn create(
        call: &mut NtCall,
        slot: UserPtr<u32>,
        attributes: UserAddr,
        max_connection_info: u32,
        max_message: u32,
        waitable: bool,
    ) -> NtResult {
        slot.addr().probe(4)?;
        let header = attributes.cast::<ObjectAttributes<u32>>().read()?;
        check_create(max_connection_info, max_message)?;
        let kind = match header.object_name {
            0 => PortKind::UnconnectedCommunication,
            _ => PortKind::ServerConnection,
        };
        let port = lpc::create_port(call.passive(), kind, waitable)?;
        let object_kind = match waitable {
            false => ObjectType::Port,
            true => ObjectType::WaitablePort,
        };
        // Whether the object took the body: from then on its deletion frees it.
        let mut taken = false;
        let result = sync::create(
            call.passive(),
            slot,
            rtl::nt::access::PORT_ALL_ACCESS,
            attributes,
            object_kind,
            |directory| {
                let id = directory.create_port(port, waitable)?;
                taken = true;
                Some(id)
            },
        );
        if !taken {
            lpc::delete_port(port);
        }
        result
    }

    /// NtCreatePort: see the module notes.
    pub fn create_port(
        call: &mut NtCall,
        slot: UserPtr<u32>,
        attributes: UserAddr,
        max_connection_info: u32,
        max_message: u32,
        _max_pool_usage: u32,
    ) -> NtResult {
        create(
            call,
            slot,
            attributes,
            max_connection_info,
            max_message,
            false,
        )
    }

    /// NtCreateWaitablePort: see the module notes.
    pub fn create_waitable_port(
        call: &mut NtCall,
        slot: UserPtr<u32>,
        attributes: UserAddr,
        max_connection_info: u32,
        max_message: u32,
        _max_pool_usage: u32,
    ) -> NtResult {
        create(
            call,
            slot,
            attributes,
            max_connection_info,
            max_message,
            true,
        )
    }

    /// NtRequestPort: see the module notes.
    pub fn request_port(call: &mut NtCall, handle: Handle, message: UserAddr) -> NtResult {
        let header = read_header(message)?;
        lpc::check_datagram(&header)?;
        let (reference, port) = reference_port(handle, 0)?;
        lpc::check_fits(&header, LPC_MAX_MESSAGE_LENGTH)?;
        let mut buf = MessageBuf::EMPTY;
        buf.header = header;
        let data = header.moved_data();
        message
            .offset(PORT_MESSAGE_SIZE as u32)
            .read(&mut buf.data[..data])?;
        lpc::request_port(call.passive(), port, &buf)?;
        drop(reference);
        Ok(STATUS_SUCCESS)
    }

    /// The receive both forms share: see the module notes.
    fn reply_wait_receive(
        call: &mut NtCall,
        handle: Handle,
        context: UserPtr<u32>,
        reply: UserAddr,
        receive: UserAddr,
        timeout: Option<i64>,
    ) -> NtResult {
        let (reference, port) = reference_port(handle, 0)?;
        if !reply.is_null() {
            return Err(STATUS_NOT_IMPLEMENTED);
        }
        let received = match lpc::receive(call.passive(), port, timeout)? {
            Receive::Woken(status) => return Ok(status),
            Receive::Message(received) => received,
        };
        drop(reference);
        let data = received.buf.moved();
        receive.write(received.buf.header.as_bytes())?;
        receive.offset(PORT_MESSAGE_SIZE as u32).write(data)?;
        context.write_optional(received.port_context)?;
        Ok(STATUS_SUCCESS)
    }

    /// The probes both forms make before they look at the port: PortContext and the receive
    /// buffer's header writable, a reply's header readable.
    fn probe(context: UserPtr<u32>, reply: UserAddr, receive: UserAddr) -> Result<(), NtStatus> {
        context.addr().probe(4)?;
        if !reply.is_null() {
            read_header(reply)?;
        }
        receive.probe(PORT_MESSAGE_SIZE as u32)?;
        Ok(())
    }

    /// NtReplyWaitReceivePort: see the module notes.
    pub fn reply_wait_receive_port(
        call: &mut NtCall,
        handle: Handle,
        context: UserPtr<u32>,
        reply: UserAddr,
        receive: UserAddr,
    ) -> NtResult {
        probe(context, reply, receive)?;
        reply_wait_receive(call, handle, context, reply, receive, None)
    }

    /// NtReplyWaitReceivePortEx: see the module notes.
    pub fn reply_wait_receive_port_ex(
        call: &mut NtCall,
        handle: Handle,
        context: UserPtr<u32>,
        reply: UserAddr,
        receive: UserAddr,
        timeout: UserPtr<u64>,
    ) -> NtResult {
        probe(context, reply, receive)?;
        let timeout = sync::timeout_of(timeout)?;
        reply_wait_receive(call, handle, context, reply, receive, timeout)
    }

    /// NtQueryInformationPort: see the module notes.
    pub fn query_information_port(
        _call: &mut NtCall,
        handle: Handle,
        _class: u32,
        information: UserAddr,
        length: u32,
        returned: UserPtr<u32>,
    ) -> NtResult {
        information.probe(length)?;
        returned.addr().probe(4)?;
        if handle.raw() != 0 {
            let read = ObjectType::Port.granted(GENERIC_READ);
            let (reference, _) = reference_port(handle, read)?;
            drop(reference);
        }
        query_answer(handle.raw())
    }
}

pub use self::connect::*;
#[cfg(target_arch = "x86")]
pub use self::services::*;

/// The host builds' stand-ins (see [`unserved`]).
#[cfg(not(target_arch = "x86"))]
mod services {
    use super::*;

    unserved! {
        create_port(UserPtr<u32>, UserAddr, u32, u32, u32);
        create_waitable_port(UserPtr<u32>, UserAddr, u32, u32, u32);
        request_port(Handle, UserAddr);
        reply_wait_receive_port(Handle, UserPtr<u32>, UserAddr, UserAddr);
        reply_wait_receive_port_ex(Handle, UserPtr<u32>, UserAddr, UserAddr, UserPtr<u64>);
        query_information_port(Handle, u32, UserAddr, u32, UserPtr<u32>);
    }
}

#[cfg(not(target_arch = "x86"))]
pub use self::services::*;

#[cfg(test)]
mod tests {
    use super::*;

    /// The asked lengths: 256 each at most, the connection information's checked first.
    #[test]
    fn a_creates_lengths_are_checked_against_256() {
        assert_eq!(check_create(256, 256), Ok(()));
        assert_eq!(check_create(0, 0), Ok(()));
        assert_eq!(check_create(257, 256), Err(STATUS_INVALID_PARAMETER_3));
        assert_eq!(check_create(257, 257), Err(STATUS_INVALID_PARAMETER_3));
        assert_eq!(check_create(256, 257), Err(STATUS_INVALID_PARAMETER_4));
    }

    /// The query answers no class: success for a port's handle, an invalid class without one.
    #[test]
    fn the_query_answers_no_class() {
        assert_eq!(query_answer(0x44), Ok(STATUS_SUCCESS));
        assert_eq!(query_answer(0), Err(STATUS_INVALID_INFO_CLASS));
    }
}
