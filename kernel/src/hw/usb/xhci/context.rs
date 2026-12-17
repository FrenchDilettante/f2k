//! The contexts: the slot context and endpoint contexts the controller keeps per device, and
//! the input context a command carries to update them.
//!
//! A device context is an array of context entries — the slot context at index 0, then one
//! endpoint context per endpoint (endpoint 0's control endpoint at index 1, its DCI) — each
//! `context_size` bytes (32 or 64, the controller's context-size flag). An input context
//! prepends an input control context (drop and add flags, the configuration value), so its
//! slot context sits at index 1 and its endpoint contexts at index DCI + 1. The DCBAA (the
//! device context base address array the controller reads) holds one 64-bit pointer per slot
//! id, entry 0 reserved for the scratchpad buffer array.
//!
//! Only the fields this driver sets are written; the rest of each entry stays zero.

use super::{read_u32, write_u32};

/// The slot context's index in a device context.
pub const DEVICE_SLOT: usize = 0;
/// Endpoint 0's context index in a device context (its DCI).
pub const DEVICE_EP0: usize = 1;
/// The input control context's index in an input context.
pub const INPUT_CONTROL: usize = 0;
/// The slot context's index in an input context.
pub const INPUT_SLOT: usize = 1;
/// Endpoint 0's context index in an input context (DCI + 1).
pub const INPUT_EP0: usize = 2;

/// The byte offset of the context entry `index` in a context array of `context_size`-byte
/// entries.
pub const fn ctx_offset(context_size: usize, index: usize) -> usize {
    index * context_size
}

/// The add-context flag for the slot context (input control context bit 0).
pub const ADD_SLOT: u32 = 1 << 0;
/// The add-context flag for endpoint 0 (input control context bit 1, its DCI).
pub const ADD_EP0: u32 = 1 << 1;

/// The endpoint type field's shift within the endpoint context's second dword (bits 5:3).
const EP_TYPE_SHIFT: u32 = 3;
/// The control endpoint type (bidirectional).
pub const EP_TYPE_CONTROL: u32 = 4 << EP_TYPE_SHIFT;

/// Write the input control context at the byte offset `at`: no drops, the contexts in `add`
/// flagged for the command.
pub fn write_input_control(mem: &mut [u8], at: usize, add: u32) {
    write_u32(mem, at, 0); // drop flags
    write_u32(mem, at + 4, add); // add flags
                                 // The configuration value, interface and alternate setting (dword
                                 // 7) stay zero: this
                                 // driver's commands address endpoint 0 of an unconfigured device.
}

/// Write a slot context at the byte offset `at` for a device on the root hub port `port` at
/// the speed `speed` (the port's speed id), with the route string `route` (0 for a root-hub
/// device) and room for `entries` endpoint contexts. `address` is the USB device address the
/// address-device command assigns when it does not block the set-address request.
pub fn write_slot_context(
    mem: &mut [u8],
    at: usize,
    route: u32,
    speed: u8,
    port: u8,
    entries: u8,
    address: u8,
) {
    // dw0: route string (bits 19:0), speed (bits 23:20), hub (bit 26), context entries
    // (bits 31:27).
    write_u32(
        mem,
        at,
        (route & 0xF_FFFF) | (u32::from(speed) << 20) | (u32::from(entries) << 27),
    );
    // dw1: max exit latency (bits 15:0, zero), root hub port number (bits 23:16), number of
    // ports (bits 31:24, zero: not a hub).
    write_u32(mem, at + 4, u32::from(port) << 16);
    // dw2: TT hub slot id, TT port number, interrupter target — all zero (no transaction
    // translator, interrupter 0).
    write_u32(mem, at + 8, 0);
    // dw3: USB device address (bits 7:0); the slot state field (bits 31:27) is the
    // controller's to write.
    write_u32(mem, at + 12, u32::from(address));
}

/// Write an endpoint context at the byte offset `at` for a control endpoint with the maximum
/// packet size `max_packet`, its transfer ring dequeuing at the bus address `dequeue` with the
/// cycle state `cycle` (the pointer's bit 0), and the average TRB length `avg_trb_len`.
pub fn write_control_endpoint(
    mem: &mut [u8],
    at: usize,
    max_packet: u16,
    dequeue: u64,
    cycle: bool,
    avg_trb_len: u16,
) {
    // dw0: endpoint state (bits 2:0, the controller's), mult, streams, LSA, interval — all
    // zero for a control endpoint.
    write_u32(mem, at, 0);
    // dw1: error count (bits 2:1, three retries), endpoint type (bits 5:3), max burst size
    // (bits 15:8, zero), maximum packet size (bits 31:16).
    write_u32(
        mem,
        at + 4,
        (3 << 1) | EP_TYPE_CONTROL | (u32::from(max_packet) << 16),
    );
    // dw2-3: the transfer ring dequeue pointer, its bit 0 the dequeue cycle state.
    write_u32(mem, at + 8, (dequeue as u32 & !0xF) | u32::from(cycle));
    write_u32(mem, at + 12, (dequeue >> 32) as u32);
    // dw4: average TRB length (bits 15:0); the max ESIT payload (bits 31:16) stays zero.
    write_u32(mem, at + 16, u32::from(avg_trb_len));
}

/// Read a slot context dword back out of a device context (the controller writes the assigned
/// address and slot state back there): `dword` is 0-3.
pub fn read_slot_context_dword(mem: &[u8], at: usize, dword: usize) -> u32 {
    read_u32(mem, at + 4 * dword)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CTX: usize = 32;

    /// The input control context carries the drop flags (zero) and the add flags at its first
    /// two dwords.
    #[test]
    fn the_input_control_context_flags_its_contexts() {
        let mut mem = [0u8; 64];
        write_input_control(&mut mem, 0, ADD_SLOT | ADD_EP0);
        assert_eq!(read_u32(&mem, 0), 0, "no drops");
        assert_eq!(read_u32(&mem, 4), 0b11, "slot and endpoint 0 added");
        assert_eq!(read_u32(&mem, 8), 0, "the rest stays zero");
    }

    /// The slot context pins the route string, speed, root port and context entries at their
    /// bit positions, and the address in the fourth dword.
    #[test]
    fn the_slot_context_pins_its_fields() {
        let mut mem = [0u8; 64];
        write_slot_context(&mut mem, 0, 0x12, 3, 5, 1, 7);
        assert_eq!(
            read_u32(&mem, 0),
            0x12 | (3 << 20) | (1 << 27),
            "route, speed, entries"
        );
        assert_eq!(read_u32(&mem, 4), 5 << 16, "root hub port 5");
        assert_eq!(read_u32(&mem, 8), 0, "no TT, interrupter 0");
        assert_eq!(read_u32(&mem, 12), 7, "USB device address 7");
        // A root-hub device: route string zero.
        let mut mem = [0u8; 64];
        write_slot_context(&mut mem, 0, 0, 1, 1, 1, 0);
        assert_eq!(read_u32(&mem, 0), (1 << 20) | (1 << 27));
    }

    /// The control endpoint context pins the endpoint type, max packet size, dequeue pointer
    /// with its cycle bit, and average TRB length.
    #[test]
    fn the_control_endpoint_context_pins_its_fields() {
        let mut mem = [0u8; 64];
        write_control_endpoint(&mut mem, 0, 64, 0x0070_0040, true, 8);
        assert_eq!(read_u32(&mem, 0), 0, "state and interval zero");
        assert_eq!(
            read_u32(&mem, 4),
            (3 << 1) | EP_TYPE_CONTROL | (64 << 16),
            "three retries, control type, 64-byte packets"
        );
        assert_eq!(
            read_u32(&mem, 8),
            0x0070_0041,
            "dequeue pointer with the cycle bit set"
        );
        assert_eq!(read_u32(&mem, 12), 0, "pointer high dword");
        assert_eq!(read_u32(&mem, 16), 8, "average TRB length");
        // The cycle bit clear.
        let mut mem = [0u8; 64];
        write_control_endpoint(&mut mem, 0, 8, 0x0070_0040, false, 8);
        assert_eq!(read_u32(&mem, 8), 0x0070_0040);
    }

    /// The context indices: the device context starts at the slot context, the input context
    /// one entry later at the input control context.
    #[test]
    fn the_context_indices_line_up() {
        assert_eq!(ctx_offset(CTX, DEVICE_SLOT), 0);
        assert_eq!(ctx_offset(CTX, DEVICE_EP0), 32);
        assert_eq!(ctx_offset(CTX, INPUT_CONTROL), 0);
        assert_eq!(ctx_offset(CTX, INPUT_SLOT), 32);
        assert_eq!(ctx_offset(CTX, INPUT_EP0), 64);
        // 64-byte contexts double the stride.
        assert_eq!(ctx_offset(64, INPUT_EP0), 128);
    }
}
