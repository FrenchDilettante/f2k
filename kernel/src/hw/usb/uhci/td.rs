//! The UHCI transfer descriptor (TD): the 16-byte schedule element, its link/control/token
//! bit layout, and the helpers that read a retired TD back (the actual length and the error
//! bits the controller writes into the control/status word; it never modifies the token).
//!
//! A control transfer is a chain of TDs linked depth-first through their link pointers and hung
//! off a queue head's element pointer ([`super::qh`]): SETUP (DATA0, 8 bytes), the optional DATA
//! stage (DATA1), and the STATUS handshake (DATA1 as USB 2.0 section 8.5.3 requires, zero length,
//! direction opposite the data stage — IN when there is no data stage). [`super::transfer`] builds
//! the chain; this module owns the raw layout.

use crate::hw::usb::CompletionStatus;

/// One transfer descriptor: link pointer, control/status, token, buffer pointer (4 dwords).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Td {
    /// Dword 0: the next schedule element's bus address in bits 31:4, the flag bits in 3:0.
    pub link: u32,
    /// Dword 1: the control bits the driver sets (active, IOC, retry count) and the status
    /// the controller writes back when it retires the TD (the error bits, active cleared, and
    /// the actual length in bits 10:0).
    pub control: u32,
    /// Dword 2: the packet identification — PID, device address, endpoint, data toggle, and
    /// the maximum length (field = bytes - 1). The controller only reads the token.
    pub token: u32,
    /// Dword 3: the data buffer's bus address.
    pub buffer: u32,
}

/// The TD's size in bytes (the link pointers' low 4 bits are flags, so elements are 16-byte
/// aligned).
pub const TD_BYTES: usize = 16;

// --- The link pointer's flag bits (dword 0) ------------------------------------------------------

/// Link bit 0: terminate — the link points at nothing (the TD is the chain's last).
pub const LINK_TERMINATE: u32 = 1 << 0;
/// Link bit 1: the link points at a queue head instead of a TD.
pub const LINK_QUEUE_HEAD: u32 = 1 << 1;
/// Link bit 2 (Vf, TD link pointers only): depth first — once this TD completes, the controller
/// goes on down the same queue within the frame instead of moving to the next queue head (UHCI
/// 1.1 section 3.2.1).
pub const LINK_DEPTH_FIRST: u32 = 1 << 2;
/// A frame list entry pointing at a TD (both low flag bits clear).
pub const ENTRY_TD: u32 = 0x0;

/// The link pointer to `next_bus`, terminated or not.
pub const fn link(next_bus: u32, terminate: bool) -> u32 {
    next_bus | if terminate { LINK_TERMINATE } else { 0 }
}

// --- The token (dword 2)
// --------------------------------------------------------------------------

/// PID field (bits 7:0): the SETUP packet.
pub const PID_SETUP: u32 = 0x2D;
/// PID field: an IN (device-to-host) packet.
pub const PID_IN: u32 = 0x69;
/// PID field: an OUT (host-to-device) packet.
pub const PID_OUT: u32 = 0xE1;

/// The device address field (bits 14:8).
pub const TOKEN_ADDR_SHIFT: u32 = 8;
/// The endpoint field (bits 18:15).
pub const TOKEN_EP_SHIFT: u32 = 15;
/// Bit 19: the data toggle (0 = DATA0, 1 = DATA1).
pub const TOKEN_TOGGLE: u32 = 1 << 19;
/// The max-length field (bits 31:21), shifted into place.
pub const TOKEN_MAXLEN_SHIFT: u32 = 21;
/// The max-length field's mask once shifted.
pub const TOKEN_MAXLEN_MASK: u32 = 0x7FF;
/// The max-length field value for a zero-length packet.
pub const MAXLEN_ZERO: u32 = 0x7FF;

/// The token for one packet: `maxlen` is the field value (bytes - 1, or [`MAXLEN_ZERO`]).
pub const fn token(pid: u32, address: u8, endpoint: u8, data1: bool, maxlen: u32) -> u32 {
    pid | ((address as u32) << TOKEN_ADDR_SHIFT)
        | (((endpoint & 0x0F) as u32) << TOKEN_EP_SHIFT)
        | if data1 { TOKEN_TOGGLE } else { 0 }
        | ((maxlen & TOKEN_MAXLEN_MASK) << TOKEN_MAXLEN_SHIFT)
}

/// The max-length field of a token.
pub const fn maxlen_field(token: u32) -> u32 {
    (token >> TOKEN_MAXLEN_SHIFT) & TOKEN_MAXLEN_MASK
}

// --- The control/status word (dword 1)
// ------------------------------------------------------------

/// Bit 23: active — set by the driver, cleared by the controller when the TD retires.
pub const CTL_ACTIVE: u32 = 1 << 23;
/// Bit 22: the device stalled the endpoint.
pub const CTL_STALLED: u32 = 1 << 22;
/// Bit 21: data buffer error (the buffer overran the TD's max length).
pub const CTL_DBE: u32 = 1 << 21;
/// Bit 20: babble detected (the device kept talking past the packet's end).
pub const CTL_BABBLE: u32 = 1 << 20;
/// Bit 19: the device NAKed. Not an error: a NAKed TD stays active and is retried on a later
/// frame, and the bit may still be set on a TD that later completed (the controller does not
/// clear it), so a retired TD's NAK bit says nothing about its outcome.
pub const CTL_NAKED: u32 = 1 << 19;
/// Bit 18: CRC error or timeout.
pub const CTL_CRC_TIMEOUT: u32 = 1 << 18;
/// Bit 17: bitstuff error.
pub const CTL_BITSTUFF: u32 = 1 << 17;
/// Bit 24: interrupt on complete — the controller latches USBSTS when this TD retires.
pub const CTL_IOC: u32 = 1 << 24;
/// Bit 26: the device is low speed.
pub const CTL_LS: u32 = 1 << 26;
/// Bit 29: short packet detect.
pub const CTL_SPD: u32 = 1 << 29;
/// Every status bit a retired TD can carry as an error (the NAK bit is not one: see
/// [`CTL_NAKED`]).
pub const CTL_ERROR_MASK: u32 = CTL_STALLED | CTL_DBE | CTL_BABBLE | CTL_CRC_TIMEOUT | CTL_BITSTUFF;
/// The retry counter field (bits 28:27): 3 attempts.
pub const CTL_RETRIES: u32 = 3 << 27;
/// The actual length field (bits 10:0): the controller writes the bytes it moved, encoded
/// bytes - 1 (UHCI 1.1, section 3.2.2, TD control and status).
pub const CTL_ACTLEN_MASK: u32 = 0x7FF;
/// The actual length field value for zero bytes. The driver builds every TD with it, so a TD
/// the controller never ran reads back as zero bytes.
pub const ACTLEN_ZERO: u32 = 0x7FF;

/// The actual length field value for `bytes` moved (bytes - 1, or [`ACTLEN_ZERO`] for none).
pub const fn actlen_field(bytes: u32) -> u32 {
    bytes.wrapping_sub(1) & CTL_ACTLEN_MASK
}

/// The bytes a TD moved, read off its control/status word: 0 while it is still active (it
/// never ran, or the controller stopped the chain before it), else the actual length field
/// decoded (bytes - 1, the zero encoding standing for 0 bytes).
pub const fn actual_len(control: u32) -> u32 {
    if !is_retired(control) {
        return 0;
    }
    control.wrapping_add(1) & CTL_ACTLEN_MASK
}

/// Whether a TD is retired (the controller cleared the active bit).
pub const fn is_retired(control: u32) -> bool {
    control & CTL_ACTIVE == 0
}

/// Whether a retired TD stopped its queue on a short packet: an IN TD (the only direction a
/// device can cut short) that moved fewer bytes than its max length asked. With SPD set the
/// controller leaves the queue's element pointer on it (UHCI 1.1 section 3.2.2).
pub const fn is_short(control: u32, token: u32) -> bool {
    let maxlen = maxlen_field(token);
    is_retired(control)
        && token & 0xFF == PID_IN
        && maxlen != MAXLEN_ZERO
        && actual_len(control) < maxlen + 1
}

/// The completion status a retired TD's control word maps to: a stall is a stall, any other
/// error bit is a plain error, and a clean retire completed.
pub const fn status_of(control: u32) -> CompletionStatus {
    if control & CTL_STALLED != 0 {
        CompletionStatus::Stalled
    } else if control & (CTL_ERROR_MASK & !CTL_STALLED) != 0 {
        CompletionStatus::Error
    } else {
        CompletionStatus::Completed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The TD is 16 bytes and the token/link builders pack the fields where the controller
    /// reads them: PID in 7:0, address in 14:8, endpoint in 18:15, toggle at 19, max length
    /// in 31:21.
    #[test]
    fn the_td_layout_packs_the_token_and_link_fields() {
        assert_eq!(core::mem::size_of::<Td>(), TD_BYTES);
        let tok = token(PID_IN, 0x12, 0x81, true, 63);
        assert_eq!(tok & 0xFF, 0x69);
        assert_eq!((tok >> TOKEN_ADDR_SHIFT) & 0x7F, 0x12);
        assert_eq!((tok >> TOKEN_EP_SHIFT) & 0xF, 0x1, "endpoint number only");
        assert_ne!(tok & TOKEN_TOGGLE, 0, "DATA1");
        assert_eq!(maxlen_field(tok), 63);

        let setup = token(PID_SETUP, 0, 0, false, 7);
        assert_eq!(setup & TOKEN_TOGGLE, 0, "the SETUP stage is DATA0");
        assert_eq!(maxlen_field(setup), 7, "the SETUP packet is 8 bytes");

        let zero = token(PID_OUT, 1, 0, false, MAXLEN_ZERO);
        assert_eq!(maxlen_field(zero), MAXLEN_ZERO);

        assert_eq!(link(0x0050_0010, false), 0x0050_0010);
        assert_eq!(link(0, true), LINK_TERMINATE);
        assert_eq!(
            ENTRY_TD, 0x0,
            "a frame list entry pointing at a TD: both flag bits clear"
        );
    }

    /// A retired TD's control word maps to the completion status: stalled, error, completed.
    #[test]
    fn the_retired_control_word_maps_to_the_completion_status() {
        assert!(is_retired(0));
        assert!(!is_retired(CTL_ACTIVE));
        assert_eq!(status_of(0), CompletionStatus::Completed);
        assert_eq!(status_of(CTL_STALLED), CompletionStatus::Stalled);
        for bit in [CTL_DBE, CTL_BABBLE, CTL_CRC_TIMEOUT, CTL_BITSTUFF] {
            assert_eq!(status_of(bit), CompletionStatus::Error, "bit {bit:#x}");
        }
        assert_eq!(
            status_of(CTL_NAKED),
            CompletionStatus::Completed,
            "a NAK left on a retired TD is not an error"
        );
        assert_eq!(
            status_of(CTL_STALLED | CTL_CRC_TIMEOUT),
            CompletionStatus::Stalled,
            "a stall wins over the other error bits"
        );
        assert_eq!(CTL_RETRIES, 3 << 27, "three attempts");
    }

    /// The actual length sits in the control/status word's bits 10:0, encoded bytes - 1 with
    /// 0x7FF for zero bytes; the token's max-length field plays no part, and a TD still active
    /// counts as zero bytes whatever its field holds.
    #[test]
    fn the_actual_length_is_read_off_the_control_word() {
        assert_eq!(actlen_field(0), ACTLEN_ZERO);
        assert_eq!(actlen_field(1), 0);
        assert_eq!(actlen_field(64), 63);
        assert_eq!(actlen_field(1023), 0x3FE);

        let retired = CTL_RETRIES | CTL_IOC;
        assert_eq!(actual_len(retired | actlen_field(18)), 18);
        assert_eq!(actual_len(retired | actlen_field(1)), 1);
        assert_eq!(actual_len(retired | ACTLEN_ZERO), 0, "the zero encoding");
        assert_eq!(
            actual_len(retired | CTL_STALLED | actlen_field(8)),
            8,
            "the length is independent of the status bits"
        );
        assert_eq!(
            actual_len(CTL_ACTIVE | actlen_field(64)),
            0,
            "an active TD never ran"
        );
        assert_eq!(actual_len(CTL_ACTIVE | CTL_RETRIES | ACTLEN_ZERO), 0);
    }

    /// A short packet is an IN TD that retired with fewer bytes than its max length; a full
    /// IN, any OUT and a zero-length handshake are not short.
    #[test]
    fn a_short_packet_is_an_in_td_that_moved_less_than_asked() {
        let in64 = token(PID_IN, 1, 1, false, 63);
        assert!(is_short(actlen_field(13), in64));
        assert!(is_short(ACTLEN_ZERO, in64), "a zero-length answer is short");
        assert!(!is_short(actlen_field(64), in64));
        assert!(!is_short(actlen_field(13), token(PID_OUT, 1, 1, false, 63)));
        assert!(!is_short(
            ACTLEN_ZERO,
            token(PID_IN, 1, 0, true, MAXLEN_ZERO)
        ));
        assert!(!is_short(CTL_ACTIVE, in64), "an active TD is not short yet");
    }
}
