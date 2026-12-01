//! Messages: a message as the kernel copies it (its header and its data, LPCP_MESSAGE's Request),
//! its block in the message pool (the message zone's), the checks a sender's header passes, and
//! the message ids.

use rtl::nt::lpc::{PortMessage, LPC_MAX_MESSAGE_LENGTH, PORT_MESSAGE_SIZE};

use super::queue::MessageId;
use crate::slots::Record;
use crate::status::*;

/// The most data a message carries after its header.
pub const MAX_DATA: usize = LPC_MAX_MESSAGE_LENGTH as usize - PORT_MESSAGE_SIZE;

/// A message as the kernel moves it: its header and its data (the DataLength's bytes rounded up to
/// a dword; the rest of the buffer is not the message's).
#[derive(Clone, Copy)]
pub struct MessageBuf {
    pub header: PortMessage,
    pub data: [u8; MAX_DATA],
}

impl MessageBuf {
    /// An empty message.
    pub const EMPTY: MessageBuf = MessageBuf {
        header: PortMessage {
            data_length: 0,
            total_length: 0,
            kind: 0,
            data_info_offset: 0,
            client_id: rtl::nt::ClientId {
                unique_process: 0,
                unique_thread: 0,
            },
            message_id: 0,
            client_view_size: 0,
        },
        data: [0; MAX_DATA],
    };

    /// The data the message moves (see [`PortMessage::moved_data`]), within the buffer.
    pub fn moved(&self) -> &[u8] {
        &self.data[..self.header.moved_data().min(MAX_DATA)]
    }
}

/// A message's block in the pool (LPCP_MESSAGE): the next message on its queue, the PortContext
/// of the communication port it came through, and the message.
#[derive(Clone, Copy)]
pub struct Message {
    pub(super) next: Option<MessageId>,
    pub(super) port_context: u32,
    pub(super) buf: MessageBuf,
}

// SAFETY: writes a whole record.
unsafe impl Record for Message {
    unsafe fn write_fresh(at: *mut Self, _: u32) {
        // SAFETY: the caller's contract.
        unsafe {
            at.write(Message {
                next: None,
                port_context: 0,
                buf: MessageBuf::EMPTY,
            })
        };
    }
}

/// A user-mode sender's header, as NtRequestPort checks it before it looks at the port: its Type
/// must be 0 (the kernel gives a datagram its type), and its data must fit in its TotalLength;
/// STATUS_INVALID_PARAMETER otherwise.
pub fn check_datagram(header: &PortMessage) -> Result<(), NtStatus> {
    if header.kind != 0 {
        return Err(STATUS_INVALID_PARAMETER);
    }
    check_lengths(header)
}

/// The lengths' own rule: DataLength and the header within TotalLength (STATUS_INVALID_PARAMETER).
pub fn check_lengths(header: &PortMessage) -> Result<(), NtStatus> {
    if u32::from(header.data_length) + PORT_MESSAGE_SIZE as u32 > u32::from(header.total_length) {
        return Err(STATUS_INVALID_PARAMETER);
    }
    Ok(())
}

/// The port's own rule, checked once the port is found: a TotalLength past its longest message is
/// STATUS_PORT_MESSAGE_TOO_LONG.
pub fn check_fits(header: &PortMessage, max_message_length: u32) -> Result<(), NtStatus> {
    if u32::from(header.total_length) > max_message_length {
        return Err(STATUS_PORT_MESSAGE_TOO_LONG);
    }
    Ok(())
}

/// The message ids (LpcpNextMessageId): one counter for every port, never zero, each id handed out
/// once before the counter wraps.
#[derive(Clone, Copy, Debug)]
pub struct MessageIds {
    next: u32,
}

impl MessageIds {
    /// The first id is 1.
    pub const fn new() -> Self {
        MessageIds { next: 1 }
    }

    /// The next id: one past the last, zero passed over.
    pub fn generate(&mut self) -> u32 {
        let id = self.next;
        self.next = match id.wrapping_add(1) {
            0 => 1,
            next => next,
        };
        id
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lpc::tests::header;

    /// A datagram's header: Type 0 alone, its data and header within TotalLength, TotalLength
    /// within the port's longest message.
    #[test]
    fn a_senders_header_is_checked_as_windows_2000_checks_it() {
        assert_eq!(check_datagram(&header(4, 0x1C)), Ok(()));
        assert_eq!(check_datagram(&header(0, 0x18)), Ok(()));
        assert_eq!(check_datagram(&header(0, 0x100)), Ok(()));
        let typed = PortMessage {
            kind: 12,
            ..header(4, 0x1C)
        };
        assert_eq!(check_datagram(&typed), Err(STATUS_INVALID_PARAMETER));
        let datagram = PortMessage {
            kind: rtl::nt::lpc::LPC_DATAGRAM,
            ..header(4, 0x1C)
        };
        assert_eq!(check_datagram(&datagram), Err(STATUS_INVALID_PARAMETER));
        assert_eq!(
            check_datagram(&header(5, 0x1C)),
            Err(STATUS_INVALID_PARAMETER)
        );
        assert_eq!(
            check_datagram(&header(0, 0x17)),
            Err(STATUS_INVALID_PARAMETER)
        );
        assert_eq!(check_fits(&header(0x130, 0x148), 0x148), Ok(()));
        assert_eq!(
            check_fits(&header(0x131, 0x149), 0x148),
            Err(STATUS_PORT_MESSAGE_TOO_LONG)
        );
        // A negative CSHORT is a length past every limit.
        assert_eq!(
            check_fits(&header(0, 0xFFFF), 0x148),
            Err(STATUS_PORT_MESSAGE_TOO_LONG)
        );
    }

    /// The ids: from 1, each one past the last, never zero, wrapping to 1.
    #[test]
    fn message_ids_are_never_zero_and_wrap_past_it() {
        let mut ids = MessageIds::new();
        assert_eq!((ids.generate(), ids.generate()), (1, 2));
        ids.next = u32::MAX;
        assert_eq!(ids.generate(), u32::MAX);
        assert_eq!(ids.generate(), 1, "zero passed over");
    }

    /// The moved data is the DataLength rounded up to a dword, within the buffer.
    #[test]
    fn a_message_moves_its_data_rounded_to_a_dword() {
        let mut buf = MessageBuf::EMPTY;
        buf.header.data_length = 5;
        assert_eq!(buf.moved().len(), 8);
        buf.header.data_length = 0xFFFF;
        assert_eq!(buf.moved().len(), MAX_DATA);
    }
}
