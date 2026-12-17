//! The LPC port calls a native program makes, wrapped safely: a port made (NtCreatePort,
//! NtCreateWaitablePort), a datagram sent (NtRequestPort), the next message received
//! (NtReplyWaitReceivePortEx, with no reply), and the port's information asked for
//! (NtQueryInformationPort), and a connection made (NtConnectPort, NtSecureConnectPort) and
//! answered (NtListenPort, NtAcceptConnectPort, NtCompleteConnectPort), as smss's and csrss's
//! servers and their clients will. A message is a PORT_MESSAGE and
//! its data, laid out as ntlpcapi.h lays it out on x86; the calls' statuses come back raw, so a
//! caller can report a refusal as Windows 2000 gives it.

use core::mem::size_of;

use crate::object::ObjectAttributes;
use crate::sys::{checked, ClientId, Handle, Status, UnicodeString, STATUS_SUCCESS};

/// STATUS_TIMEOUT: a receive's timeout ended its wait.
const STATUS_TIMEOUT: Status = 0x0000_0102;

/// PORT_MESSAGE (0x18 bytes): the data's length and the whole message's, its type, its data
/// information's offset, the sending client, the message's id, the client's view size (or the
/// callback's id).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PortMessage {
    pub data_length: u16,
    pub total_length: u16,
    pub kind: u16,
    pub data_info_offset: u16,
    pub client_id: ClientId,
    pub message_id: u32,
    pub client_view_size: u32,
}

/// The most data a message carries after its header (a port's 0x148 bytes, header included).
pub const MAX_DATA: usize = 0x148 - size_of::<PortMessage>();

/// A message: its header and room for the most data a port carries.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct Message {
    pub header: PortMessage,
    pub data: [u8; MAX_DATA],
}

const _: () = {
    assert!(size_of::<PortMessage>() == 0x18);
    assert!(size_of::<Message>() == 0x148);
};

impl Message {
    /// A message of Type 0 carrying `data` (cut at [`MAX_DATA`]): DataLength its length,
    /// TotalLength that and the header's.
    pub fn of(data: &[u8]) -> Self {
        let length = data.len().min(MAX_DATA);
        let mut message = Self {
            header: PortMessage::default(),
            data: [0; MAX_DATA],
        };
        message.data[..length].copy_from_slice(&data[..length]);
        message.header.data_length = length as u16;
        message.header.total_length = (length + size_of::<PortMessage>()) as u16;
        message
    }

    /// The data its DataLength names (within the room).
    pub fn data(&self) -> &[u8] {
        &self.data[..usize::from(self.header.data_length).min(MAX_DATA)]
    }
}

#[link(name = "ntdll", kind = "raw-dylib", import_name_type = "undecorated")]
unsafe extern "system" {
    fn NtCreatePort(
        handle: *mut u32,
        attributes: *const ObjectAttributes,
        max_connection_info: u32,
        max_message: u32,
        max_pool_usage: u32,
    ) -> Status;
    fn NtCreateWaitablePort(
        handle: *mut u32,
        attributes: *const ObjectAttributes,
        max_connection_info: u32,
        max_message: u32,
        max_pool_usage: u32,
    ) -> Status;
    fn NtRequestPort(port: u32, message: *const Message) -> Status;
    fn NtReplyWaitReceivePortEx(
        port: u32,
        context: *mut u32,
        reply: *const Message,
        receive: *mut Message,
        timeout: *const i64,
    ) -> Status;
    fn NtSecureConnectPort(
        handle: *mut u32,
        name: *const UnicodeString,
        qos: *const QualityOfService,
        client_view: *mut u8,
        required_sid: *const u8,
        server_view: *mut u8,
        max_message: *mut u32,
        info: *mut u8,
        info_length: *mut u32,
    ) -> Status;
    fn NtConnectPort(
        handle: *mut u32,
        name: *const UnicodeString,
        qos: *const QualityOfService,
        client_view: *mut u8,
        server_view: *mut u8,
        max_message: *mut u32,
        info: *mut u8,
        info_length: *mut u32,
    ) -> Status;
    fn NtListenPort(port: u32, request: *mut Message) -> Status;
    fn NtAcceptConnectPort(
        handle: *mut u32,
        context: u32,
        request: *const Message,
        accept: u8,
        server_view: *mut u8,
        client_view: *mut u8,
    ) -> Status;
    fn NtCompleteConnectPort(port: u32) -> Status;
    fn NtQueryInformationPort(
        port: u32,
        class: u32,
        information: *mut u8,
        length: u32,
        returned: *mut u32,
    ) -> Status;
}

/// What a port's create asks: its name (none: an unconnected port), whether it is waitable, the
/// lengths its creator asks for (Windows 2000 checks them against 256 and keeps its own), and the
/// security descriptor to create it with (none: the kind's default — a port's is a NULL DACL,
/// which grants every access). An unnamed port takes no descriptor.
pub struct PortRequest<'a> {
    pub name: Option<&'a [u16]>,
    pub waitable: bool,
    pub max_connection_info: u32,
    pub max_message: u32,
    pub security: Option<&'a [u8]>,
}

/// NtCreatePort or NtCreateWaitablePort, as `request` asks.
pub fn create_port(request: &PortRequest) -> Result<Handle, Status> {
    let name = request.name.map(UnicodeString::of).transpose()?;
    let attributes = match &name {
        Some(name) => match request.security {
            Some(security) => ObjectAttributes::with_descriptor(None, name, 0, security.as_ptr()),
            None => ObjectAttributes::new(None, name, 0),
        },
        None => ObjectAttributes::unnamed(),
    };
    let create = match request.waitable {
        false => NtCreatePort,
        true => NtCreateWaitablePort,
    };
    let mut raw = 0;
    // SAFETY: the handle's slot on this frame, the attributes and their name borrowed for the call.
    checked(unsafe {
        create(
            &raw mut raw,
            &raw const attributes,
            request.max_connection_info,
            request.max_message,
            0,
        )
    })?;
    Ok(Handle::owned(raw))
}

/// NtRequestPort: `message` sent through `port` as a datagram.
pub fn request(port: &Handle, message: &Message) -> Result<(), Status> {
    // SAFETY: a handle of the program's own, the message borrowed for the call.
    checked(unsafe { NtRequestPort(port.raw(), message) })
}

/// What a receive gave: the message and the PortContext of the port it came through.
pub struct Received {
    pub message: Message,
    pub context: u32,
}

/// NtReplyWaitReceivePortEx with no reply: the next message on `port`'s queue, waited for at most
/// `timeout` milliseconds (none: for ever); none when the timeout ended the wait.
pub fn receive(port: &Handle, timeout: Option<u32>) -> Result<Option<Received>, Status> {
    receive_on(port.raw(), timeout)
}

/// [`receive`] on the handle value `port`, which another of the program's threads owns and keeps
/// open for the call.
pub fn receive_on(port: u32, timeout: Option<u32>) -> Result<Option<Received>, Status> {
    let interval = timeout.map(|milliseconds| -i64::from(milliseconds) * 10_000);
    let at = interval
        .as_ref()
        .map_or(core::ptr::null(), core::ptr::from_ref);
    let mut message = Message::of(&[]);
    let mut context = 0;
    // SAFETY: a handle value (a bad one is refused); the context and the message on this frame, the
    // message of a port's largest size; the timeout borrowed for the call (null: none).
    let status = unsafe {
        NtReplyWaitReceivePortEx(
            port,
            &raw mut context,
            core::ptr::null(),
            &raw mut message,
            at,
        )
    };
    match status {
        STATUS_SUCCESS => Ok(Some(Received { message, context })),
        STATUS_TIMEOUT => Ok(None),
        status => Err(status),
    }
}

/// NtQueryInformationPort, class 0 into a 4-byte buffer: its status, and the ReturnLength it left
/// (zero before the call).
pub fn query_information(port: &Handle) -> (Status, u32) {
    let mut buffer = [0u8; 4];
    let mut returned = 0;
    // SAFETY: a handle of the program's own, the buffer and ReturnLength on this frame.
    let status = unsafe {
        NtQueryInformationPort(
            port.raw(),
            0,
            buffer.as_mut_ptr(),
            buffer.len() as u32,
            &raw mut returned,
        )
    };
    (status, returned)
}

/// SECURITY_QUALITY_OF_SERVICE: its length, the impersonation level, the tracking mode, whether
/// only the enabled part of the token is seen.
#[repr(C)]
struct QualityOfService {
    length: u32,
    impersonation_level: u32,
    context_tracking: u8,
    effective_only: u8,
}

const _: () = assert!(size_of::<QualityOfService>() == 12);

/// What a connect asks: the connection port's name, the server's user it requires (a secure
/// connect), and the connection information it offers (`info`'s first `offered` bytes; the
/// server's answer comes back into it).
pub struct ConnectRequest<'a> {
    pub name: &'a [u16],
    pub required_sid: Option<&'a [u8]>,
    pub info: &'a mut [u8],
    pub offered: u32,
}

/// What a connect answered: its status, the client port (accepted), the MaxMessageLength and the
/// ConnectionInformationLength it wrote (left at zero and `offered` when it wrote none).
pub struct ConnectReply {
    pub status: Status,
    pub port: Option<Handle>,
    pub max_message: u32,
    pub info_length: u32,
}

/// NtConnectPort, or NtSecureConnectPort with a required SID, with no views and a static
/// impersonation-level quality of service.
pub fn connect(request: &mut ConnectRequest) -> Result<ConnectReply, Status> {
    let name = UnicodeString::of(request.name)?;
    let qos = QualityOfService {
        length: size_of::<QualityOfService>() as u32,
        impersonation_level: 2,
        context_tracking: 0,
        effective_only: 0,
    };
    let (mut raw, mut max_message) = (0u32, 0u32);
    let mut info_length = request.offered.min(request.info.len() as u32);
    let info = request.info.as_mut_ptr();
    let null = core::ptr::null_mut();
    let status = match request.required_sid {
        // SAFETY: the slots and the information on this frame or the caller's (of the length
        // given), the name and the quality of service borrowed for the call, no views.
        None => unsafe {
            NtConnectPort(
                &raw mut raw,
                &raw const name,
                &raw const qos,
                null,
                null,
                &raw mut max_message,
                info,
                &raw mut info_length,
            )
        },
        // SAFETY: as above, the SID borrowed for the call.
        Some(sid) => unsafe {
            NtSecureConnectPort(
                &raw mut raw,
                &raw const name,
                &raw const qos,
                null,
                sid.as_ptr(),
                null,
                &raw mut max_message,
                info,
                &raw mut info_length,
            )
        },
    };
    Ok(ConnectReply {
        status,
        port: (status == STATUS_SUCCESS).then(|| Handle::owned(raw)),
        max_message,
        info_length,
    })
}

/// NtListenPort: the next connection request on `port`, waited for.
pub fn listen(port: &Handle) -> Result<Message, Status> {
    let mut message = Message::of(&[]);
    // SAFETY: a handle of the program's own, the message on this frame, of a port's largest size.
    checked(unsafe { NtListenPort(port.raw(), &raw mut message) })?;
    Ok(message)
}

/// NtAcceptConnectPort with no views: `request` (a connection request's header, its data the
/// information left for the client) accepted with `context`, or refused. The server
/// communication port's handle when accepted.
pub fn accept(request: &Message, context: u32, accept: bool) -> Result<Option<Handle>, Status> {
    let mut raw = 0u32;
    let null = core::ptr::null_mut();
    // SAFETY: the slot on this frame, the request borrowed for the call, no views.
    checked(unsafe {
        NtAcceptConnectPort(&raw mut raw, context, request, u8::from(accept), null, null)
    })?;
    Ok((accept && raw != 0).then(|| Handle::owned(raw)))
}

/// NtCompleteConnectPort: the accepted client woken.
pub fn complete(port: &Handle) -> Result<(), Status> {
    // SAFETY: a handle of the program's own.
    checked(unsafe { NtCompleteConnectPort(port.raw()) })
}
