//! The message: CSR_API_MSG's header and layout, as Windows 2000's.

/// The message header's fields, by offset: Windows 2000's layout ([`CsrApiMsg`] as a structure).
pub mod header {
    /// The PORT_MESSAGE that leads every LPC message (unused here: no port carries the message).
    pub const PORT_MESSAGE: usize = 0x00;
    /// The capture buffer the client's call names (null: F2K's server reads the client's memory).
    pub const CAPTURE_BUFFER: usize = 0x18;
    /// The API number the call names.
    pub const API_NUMBER: usize = 0x1C;
    /// The server's answer: an NTSTATUS, which CsrClientCallServer returns too.
    pub const RETURN_VALUE: usize = 0x20;
    pub const RESERVED: usize = 0x24;
    /// The API's own data starts here.
    pub const DATA: usize = 0x28;
}

/// The most API data a message carries, in dwords (the server reads no more).
pub const DATA_WORDS: usize = 9;

/// A whole message's size: the header and the largest API data.
pub const MESSAGE_BYTES: usize = header::DATA + 4 * DATA_WORDS;

/// The PORT_MESSAGE leading every LPC message: LPC's own ([`crate::nt::lpc`]). No port carries
/// F2K's console messages: the server neither reads nor writes it.
pub use crate::nt::lpc::PortMessage;

/// A CSR_API_MSG from a 32-bit caller: the LPC header, the capture buffer, the API number, the
/// answer (an NTSTATUS), a reserved word, then the API's data, as many dwords as the call's length
/// names (the rest untouched, as Windows 2000's port copies only the message's own length).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CsrApiMsg {
    pub header: PortMessage,
    pub capture_buffer: u32,
    pub api_number: u32,
    pub return_value: u32,
    pub reserved: u32,
    pub data: [u32; DATA_WORDS],
}

const _: () = {
    use core::mem::{offset_of, size_of};
    assert!(size_of::<PortMessage>() == header::CAPTURE_BUFFER);
    assert!(offset_of!(CsrApiMsg, header) == header::PORT_MESSAGE);
    assert!(offset_of!(CsrApiMsg, capture_buffer) == header::CAPTURE_BUFFER);
    assert!(offset_of!(CsrApiMsg, api_number) == header::API_NUMBER);
    assert!(offset_of!(CsrApiMsg, return_value) == header::RETURN_VALUE);
    assert!(offset_of!(CsrApiMsg, reserved) == header::RESERVED);
    assert!(offset_of!(CsrApiMsg, data) == header::DATA);
    assert!(size_of::<CsrApiMsg>() == MESSAGE_BYTES);
};

// SAFETY: the header (plain data, above) and dwords, with no padding (the asserts above pin every
// field's offset and the size), every bit pattern a value.
unsafe impl crate::pod::Pod for CsrApiMsg {}

/// The console server's index among csrss's servers (Windows 2000's CONSRV_SERVERDLL_INDEX).
pub const CONSOLE_SERVER: u32 = 2;
