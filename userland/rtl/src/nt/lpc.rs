//! The local procedure call's structures, as NT 5.0 lays them out on x86 (ntlpcapi.h's, which the
//! DDK leaves out): PORT_MESSAGE, the header leading every message ([`PortMessage`]); the message
//! types (`LPC_*`); the limits NtCreatePort checks and the ones a port keeps; the shared-section
//! views a connection maps (PORT_VIEW, REMOTE_PORT_VIEW); and the request data a message names
//! (PORT_DATA_INFORMATION). One definition for the kernel that moves the messages, ntdll, and the
//! servers and clients (smss, csrss, the native programs).
//!
//! Every pointer-sized field is a `u32` (a 32-bit process's); the lengths are CSHORTs read
//! unsigned (a negative length is a length past every limit).

use core::mem::{offset_of, size_of};

use super::ClientId;
use crate::pod::Pod;

/// A PORT_MESSAGE (0x18 bytes): the data's length and the whole message's (header included), the
/// message's type, the offset of its PORT_DATA_INFORMATION (zero for none), the sending client
/// (its process and thread), the message's id, and the client's view size (a connection request)
/// or the callback's id (a request).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PortMessage {
    pub data_length: u16,
    pub total_length: u16,
    pub kind: u16,
    pub data_info_offset: u16,
    pub client_id: ClientId<u32>,
    pub message_id: u32,
    pub client_view_size: u32,
}

const _: () = {
    assert!(size_of::<PortMessage>() == PORT_MESSAGE_SIZE);
    assert!(offset_of!(PortMessage, kind) == 0x04);
    assert!(offset_of!(PortMessage, client_id) == 0x08);
    assert!(offset_of!(PortMessage, message_id) == 0x10);
    assert!(offset_of!(PortMessage, client_view_size) == 0x14);
};

// SAFETY: 16- and 32-bit integers and a CLIENT_ID of two dwords, back to back with no padding (the
// asserts above pin the size and offsets), every bit pattern a value.
unsafe impl Pod for PortMessage {}

impl PortMessage {
    /// The message's type, the kernel's flag ([`LPC_KERNELMODE_MESSAGE`]) aside.
    pub fn message_type(&self) -> u16 {
        self.kind & !LPC_KERNELMODE_MESSAGE
    }

    /// The bytes of data that follow the header when the message is moved: its DataLength rounded
    /// up to a dword, as Windows 2000's LpcpMoveMessage copies them.
    pub fn moved_data(&self) -> usize {
        (usize::from(self.data_length) + 3) & !3
    }
}

/// PORT_MESSAGE's size, the header every message starts with.
pub const PORT_MESSAGE_SIZE: usize = 0x18;

/// The message types (PORT_MESSAGE's Type).
pub const LPC_NEW_MESSAGE: u16 = 0;
pub const LPC_REQUEST: u16 = 1;
pub const LPC_REPLY: u16 = 2;
pub const LPC_DATAGRAM: u16 = 3;
pub const LPC_LOST_REPLY: u16 = 4;
pub const LPC_PORT_CLOSED: u16 = 5;
pub const LPC_CLIENT_DIED: u16 = 6;
pub const LPC_EXCEPTION: u16 = 7;
pub const LPC_DEBUG_EVENT: u16 = 8;
pub const LPC_ERROR_EVENT: u16 = 9;
pub const LPC_CONNECTION_REQUEST: u16 = 10;
/// The flag the kernel's own messages carry in Type.
pub const LPC_KERNELMODE_MESSAGE: u16 = 0x8000;

/// PORT_MAXIMUM_MESSAGE_LENGTH: the bound NtCreatePort checks its MaxConnectionInfoLength and
/// MaxMessageLength against.
pub const PORT_MAXIMUM_MESSAGE_LENGTH: u32 = 256;
/// The longest message a port carries, its header included: the message zone's block less the
/// kernel's own header (LPCP_MESSAGE's), whatever NtCreatePort was asked; what NtConnectPort
/// reports as the port's MaxMessageLength.
pub const LPC_MAX_MESSAGE_LENGTH: u32 = 0x148;
/// The connection request's own header between the PORT_MESSAGE and the connection information
/// (LPCP_CONNECTION_MESSAGE).
pub const LPC_CONNECTION_MESSAGE_SIZE: u32 = 0x2C;
/// The longest connection information a port carries: the longest message less the two headers.
pub const LPC_MAX_CONNECTION_INFO_LENGTH: u32 =
    LPC_MAX_MESSAGE_LENGTH - PORT_MESSAGE_SIZE as u32 - LPC_CONNECTION_MESSAGE_SIZE;

const _: () = assert!(LPC_MAX_CONNECTION_INFO_LENGTH == 0x104);

/// A PORT_VIEW (0x18 bytes): a section a connection maps in both processes, as its owner passes it
/// (its structure's length, the section's handle, the offset in it, the view's size) and as the
/// kernel answers it (the view's base in the owner, and in the other process).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PortView {
    pub length: u32,
    pub section_handle: u32,
    pub section_offset: u32,
    pub view_size: u32,
    pub view_base: u32,
    pub view_remote_base: u32,
}

// SAFETY: six dwords, no padding (the size is asserted below), every bit pattern a value.
unsafe impl Pod for PortView {}

/// A REMOTE_PORT_VIEW (0x0C bytes): the other side's view as a process receives it (its
/// structure's length, the view's size and its base in the receiving process).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RemotePortView {
    pub length: u32,
    pub view_size: u32,
    pub view_base: u32,
}

// SAFETY: three dwords, no padding (the size is asserted below), every bit pattern a value.
unsafe impl Pod for RemotePortView {}

/// A PORT_DATA_ENTRY: one range of the client's memory a request names, which the server reads and
/// writes with NtReadRequestData and NtWriteRequestData.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PortDataEntry {
    pub base: u32,
    pub size: u32,
}

// SAFETY: two dwords, no padding, every bit pattern a value.
unsafe impl Pod for PortDataEntry {}

/// PORT_DATA_INFORMATION's fixed part: the count of [`PortDataEntry`] records that follow it, at
/// the message's DataInfoOffset.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PortDataInformation {
    pub count_data_entries: u32,
}

// SAFETY: one dword, every bit pattern a value.
unsafe impl Pod for PortDataInformation {}

const _: () = {
    assert!(size_of::<PortView>() == 0x18);
    assert!(size_of::<RemotePortView>() == 0x0C);
    assert!(size_of::<PortDataEntry>() == 0x08);
    assert!(size_of::<PortDataInformation>() == 0x04);
};

#[cfg(test)]
mod tests {
    use super::*;

    /// The header's fields sit where ntlpcapi.h puts them, and a moved message carries its data
    /// rounded up to a dword.
    #[test]
    fn the_header_lays_out_as_windows_2000s() {
        let message = PortMessage {
            data_length: 5,
            total_length: 0x1D,
            kind: LPC_DATAGRAM | LPC_KERNELMODE_MESSAGE,
            data_info_offset: 0,
            client_id: ClientId {
                unique_process: 0x10,
                unique_thread: 0x14,
            },
            message_id: 7,
            client_view_size: 0,
        };
        let bytes = message.as_bytes();
        assert_eq!(&bytes[..6], &[5, 0, 0x1D, 0, 3, 0x80]);
        assert_eq!(&bytes[8..12], &[0x10, 0, 0, 0]);
        assert_eq!(&bytes[0x10..0x14], &[7, 0, 0, 0]);
        assert_eq!(message.message_type(), LPC_DATAGRAM);
        assert_eq!(message.moved_data(), 8);
        let empty = PortMessage::default();
        assert_eq!(empty.moved_data(), 0);
    }
}
