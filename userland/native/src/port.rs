//! The LPC port calls a native program makes, wrapped safely: a port made (NtCreatePort,
//! NtCreateWaitablePort), a datagram sent (NtRequestPort), the next message received
//! (NtReplyWaitReceivePortEx, with no reply), and the port's information asked for
//! (NtQueryInformationPort), as smss's and csrss's servers will. A message is a PORT_MESSAGE and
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
    fn NtQueryInformationPort(
        port: u32,
        class: u32,
        information: *mut u8,
        length: u32,
        returned: *mut u32,
    ) -> Status;
}

/// What a port's create asks: its name (none: an unconnected port), whether it is waitable, and
/// the lengths its creator asks for (Windows 2000 checks them against 256 and keeps its own).
pub struct PortRequest<'a> {
    pub name: Option<&'a [u16]>,
    pub waitable: bool,
    pub max_connection_info: u32,
    pub max_message: u32,
}

/// NtCreatePort or NtCreateWaitablePort, as `request` asks.
pub fn create_port(request: &PortRequest) -> Result<Handle, Status> {
    let name = request.name.map(UnicodeString::of).transpose()?;
    let attributes = match &name {
        Some(name) => ObjectAttributes::new(None, name, 0),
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
