//! The transfer request block (TRB): the 16-byte descriptor every xHCI ring is made of, its
//! control-bit layout, the builders for the TRBs this driver enqueues, and the decoders for the
//! events the controller writes back.
//!
//! A TRB is four little-endian dwords: a 64-bit parameter, a 32-bit status, and a 32-bit
//! control. The control dword carries the cycle bit (bit 0), the flag bits (toggle cycle 1,
//! interrupt-on-short-packet 2, chain 4, interrupt-on-complete 5, immediate data 6, block set
//! address request / block event interrupt 9), the TRB type (bits 15:10) and, for the transfer
//! TRBs, the transfer-type or direction field (bits 17:16). Event TRBs report the completion
//! code in the status dword's bits 31:24, the residual transfer length in its bits 23:0, and
//! the slot and endpoint ids in the control dword's bits 31:24 and 20:16.

/// A TRB: the parameter, status and control dwords.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Trb(pub [u32; 4]);

/// The control dword's bit 0: the cycle bit. A consumer owns a TRB while its cycle bit matches
/// the consumer's own cycle state; producers and consumers each flip their state when they wrap
/// the ring.
pub const CYCLE: u32 = 1 << 0;
/// Bit 1: toggle cycle (link TRBs: flip the consumer's cycle state when followed).
pub const TOGGLE_CYCLE: u32 = 1 << 1;
/// Bit 2: interrupt on short packet (data TRBs: report a short data stage on this TRB).
pub const ISP: u32 = 1 << 2;
/// Bit 4: chain (the TD continues at the next TRB).
pub const CHAIN: u32 = 1 << 4;
/// Bit 5: interrupt on complete (report an event on this TRB).
pub const IOC: u32 = 1 << 5;
/// Bit 6: immediate data (the parameter dword carries the data itself, a SETUP packet).
pub const IDT: u32 = 1 << 6;
/// Bit 9, on an Address Device command: block set address request (the device stays at the
/// default address).
pub const BSR: u32 = 1 << 9;

/// The TRB type field's shift within the control dword (bits 15:10).
pub const TYPE_SHIFT: u32 = 10;
/// A normal TRB (bulk/interrupt data).
pub const TYPE_NORMAL: u32 = 1 << TYPE_SHIFT;
/// A setup stage TRB.
pub const TYPE_SETUP: u32 = 2 << TYPE_SHIFT;
/// A data stage TRB.
pub const TYPE_DATA: u32 = 3 << TYPE_SHIFT;
/// A status stage TRB.
pub const TYPE_STATUS: u32 = 4 << TYPE_SHIFT;
/// A link TRB (the last entry of a ring, pointing back at its base).
pub const TYPE_LINK: u32 = 6 << TYPE_SHIFT;
/// An enable slot command.
pub const TYPE_ENABLE_SLOT: u32 = 9 << TYPE_SHIFT;
/// A disable slot command.
pub const TYPE_DISABLE_SLOT: u32 = 10 << TYPE_SHIFT;
/// An address device command.
pub const TYPE_ADDRESS_DEVICE: u32 = 11 << TYPE_SHIFT;
/// A configure endpoint command.
pub const TYPE_CONFIGURE_ENDPOINT: u32 = 12 << TYPE_SHIFT;
/// An evaluate context command.
pub const TYPE_EVALUATE_CONTEXT: u32 = 13 << TYPE_SHIFT;
/// A reset endpoint command.
pub const TYPE_RESET_ENDPOINT: u32 = 14 << TYPE_SHIFT;
/// A stop endpoint command.
pub const TYPE_STOP_ENDPOINT: u32 = 15 << TYPE_SHIFT;
/// A set TR dequeue pointer command.
pub const TYPE_SET_DEQUEUE: u32 = 16 << TYPE_SHIFT;
/// A no-op command.
pub const TYPE_NOOP_COMMAND: u32 = 23 << TYPE_SHIFT;
/// A transfer event.
pub const TYPE_TRANSFER_EVENT: u32 = 32 << TYPE_SHIFT;
/// A command completion event.
pub const TYPE_COMMAND_COMPLETION: u32 = 33 << TYPE_SHIFT;
/// A port status change event.
pub const TYPE_PORT_STATUS_CHANGE: u32 = 34 << TYPE_SHIFT;

/// The setup stage TRB's transfer-type field (control bits 17:16): no data stage.
pub const TRT_NONE: u32 = 0 << 16;
/// The setup stage TRB's transfer-type field: an OUT data stage follows.
pub const TRT_OUT: u32 = 2 << 16;
/// The setup stage TRB's transfer-type field: an IN data stage follows.
pub const TRT_IN: u32 = 3 << 16;
/// The data or status stage TRB's direction field (control bit 16): OUT.
pub const DIR_OUT: u32 = 0 << 16;
/// The data or status stage TRB's direction field: IN.
pub const DIR_IN: u32 = 1 << 16;

/// Completion code 1: success.
pub const CC_SUCCESS: u8 = 1;
/// Completion code 4: USB transaction error (the device did not answer).
pub const CC_TRANSACTION_ERROR: u8 = 4;
/// Completion code 6: stall error (the device stalled the endpoint).
pub const CC_STALL: u8 = 6;
/// Completion code 13: short packet (the device sent less than the TRB asked for).
pub const CC_SHORT: u8 = 13;
/// Completion code 19: context state error (a command the endpoint's state refuses).
pub const CC_CONTEXT_STATE: u8 = 19;
/// Completion code 24: command ring stopped.
pub const CC_COMMAND_RING_STOPPED: u8 = 24;
/// Completion code 26: stopped (an endpoint stop retired the transfer).
pub const CC_STOPPED: u8 = 26;

impl Trb {
    /// The TRB with `parameter`, `status` and `control` (no cycle bit set).
    pub const fn new(parameter: u64, status: u32, control: u32) -> Self {
        Trb([parameter as u32, (parameter >> 32) as u32, status, control])
    }

    /// The 64-bit parameter (dwords 0-1).
    pub fn parameter(self) -> u64 {
        u64::from(self.0[0]) | (u64::from(self.0[1]) << 32)
    }

    /// The status dword.
    pub fn status(self) -> u32 {
        self.0[2]
    }

    /// The control dword.
    pub fn control(self) -> u32 {
        self.0[3]
    }

    /// The cycle bit.
    pub fn cycle(self) -> bool {
        self.control() & CYCLE != 0
    }

    /// The TRB with its cycle bit set to `cycle`.
    pub fn with_cycle(self, cycle: bool) -> Self {
        let mut trb = self;
        trb.0[3] = (trb.0[3] & !CYCLE) | u32::from(cycle);
        trb
    }

    /// The TRB type (control bits 15:10).
    pub fn trb_type(self) -> u32 {
        self.control() & (0x3F << TYPE_SHIFT)
    }

    /// An event's completion code (status bits 31:24).
    pub fn completion_code(self) -> u8 {
        (self.status() >> 24) as u8
    }

    /// A transfer event's residual length: what of the TRB's length was not moved. The Transfer
    /// Event TRB carries it in status bits 23:0 (the legal range for a non-Event-Data event is
    /// 0 to 10000h, which needs bit 16); transfer TRBs themselves carry their length in bits
    /// 16:0, a different field.
    pub fn residual(self) -> u32 {
        self.status() & 0xFF_FFFF
    }

    /// An event's slot id (control bits 31:24).
    pub fn slot_id(self) -> u8 {
        (self.control() >> 24) as u8
    }

    /// An event's endpoint id (control bits 20:16).
    pub fn endpoint_id(self) -> u8 {
        ((self.control() >> 16) & 0x1F) as u8
    }

    /// A port status change event's port id (parameter bits 31:24).
    pub fn port_id(self) -> u8 {
        (self.parameter() >> 24) as u8
    }
}

/// A link TRB pointing back at the ring's base, terminating the pass whose cycle bit is
/// `cycle`; the toggle-cycle bit flips the consumer's cycle state when it is followed.
pub fn link(base: u64, cycle: bool) -> Trb {
    Trb::new(base, 0, TYPE_LINK | TOGGLE_CYCLE).with_cycle(cycle)
}

/// A setup stage TRB carrying the 8-byte SETUP packet as immediate data, with the data stage's
/// direction in `trt` ([`TRT_NONE`], [`TRT_OUT`] or [`TRT_IN`]).
pub fn setup_stage(packet: &[u8; 8], trt: u32) -> Trb {
    Trb::new(u64::from_le_bytes(*packet), 8, TYPE_SETUP | IDT | trt)
}

/// A data stage TRB moving `len` bytes at the bus address `buffer`, IN when `dir_in`; the ISP
/// bit asks for an event on a short packet, so the driver learns how much actually moved.
pub fn data_stage(buffer: u64, len: u32, dir_in: bool) -> Trb {
    Trb::new(
        buffer,
        len,
        TYPE_DATA | ISP | if dir_in { DIR_IN } else { DIR_OUT },
    )
}

/// A status stage TRB, IN when `dir_in` (the opposite of the data stage's direction); the IOC
/// bit makes it the TRB whose event completes the transfer.
pub fn status_stage(dir_in: bool) -> Trb {
    Trb::new(
        0,
        0,
        TYPE_STATUS | IOC | if dir_in { DIR_IN } else { DIR_OUT },
    )
}

/// A normal TRB moving `len` bytes at the bus address `buffer` on a bulk or interrupt endpoint,
/// IN when `dir_in`. The IOC bit makes the TRB's event complete the transfer; the ISP bit (IN
/// only) reports a short packet's residual on that event, so the driver learns how many bytes
/// actually moved.
pub fn normal_stage(buffer: u64, len: u32, dir_in: bool) -> Trb {
    Trb::new(
        buffer,
        len,
        TYPE_NORMAL | IOC | if dir_in { DIR_IN | ISP } else { DIR_OUT },
    )
}

/// An enable slot command.
pub fn enable_slot() -> Trb {
    Trb::new(0, 0, TYPE_ENABLE_SLOT)
}

/// A disable slot command for `slot`.
pub fn disable_slot(slot: u8) -> Trb {
    Trb::new(0, 0, TYPE_DISABLE_SLOT | (u32::from(slot) << 24))
}

/// An address device command: the input context at the bus address `input_ctx`, for `slot`,
/// blocking the set-address request when `bsr` (the device stays at the default address).
pub fn address_device(input_ctx: u64, slot: u8, bsr: bool) -> Trb {
    Trb::new(
        input_ctx,
        0,
        TYPE_ADDRESS_DEVICE | if bsr { BSR } else { 0 } | (u32::from(slot) << 24),
    )
}

/// A configure endpoint command: the input context at the bus address `input_ctx`, for `slot`,
/// adding (and dropping, per its control context) the endpoint contexts it carries.
pub fn configure_endpoint(input_ctx: u64, slot: u8) -> Trb {
    Trb::new(
        input_ctx,
        0,
        TYPE_CONFIGURE_ENDPOINT | (u32::from(slot) << 24),
    )
}

/// A stop endpoint command for `slot`'s endpoint `epid` (the DCI).
pub fn stop_endpoint(slot: u8, epid: u8) -> Trb {
    Trb::new(
        0,
        0,
        TYPE_STOP_ENDPOINT | (u32::from(epid) << 16) | (u32::from(slot) << 24),
    )
}

/// A Reset Endpoint command for `slot`'s endpoint `epid` (its DCI), with the Transfer State
/// Preserve flag clear: the reset clears the halt and the endpoint's data toggle. This is the
/// recovery from a halted endpoint — a Stop Endpoint command is refused in the Halted state.
pub fn reset_endpoint(slot: u8, epid: u8) -> Trb {
    Trb::new(
        0,
        0,
        TYPE_RESET_ENDPOINT | (u32::from(epid) << 16) | (u32::from(slot) << 24),
    )
}

/// A set TR dequeue pointer command: the endpoint's ring resumes at the bus address `dequeue`
/// with the cycle state `cycle` (the pointer's bit 0), for `slot`'s endpoint `epid`.
pub fn set_dequeue(dequeue: u64, cycle: bool, slot: u8, epid: u8) -> Trb {
    Trb::new(
        dequeue | u64::from(cycle),
        0,
        TYPE_SET_DEQUEUE | (u32::from(epid) << 16) | (u32::from(slot) << 24),
    )
}

/// A no-op command (the command ring's liveness probe).
pub fn noop_command() -> Trb {
    Trb::new(0, 0, TYPE_NOOP_COMMAND)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The dword layout: the parameter spans dwords 0-1 little-endian, and the control dword's
    /// fields sit at their spec positions.
    #[test]
    fn the_dword_layout_and_the_field_decoders() {
        let trb = Trb::new(0x1122_3344_5566_7788, 0xAABB_CCDD, 0xEEFF_0011);
        assert_eq!(trb.0, [0x5566_7788, 0x1122_3344, 0xAABB_CCDD, 0xEEFF_0011]);
        assert_eq!(trb.parameter(), 0x1122_3344_5566_7788);
        assert_eq!(trb.status(), 0xAABB_CCDD);
        assert_eq!(trb.control(), 0xEEFF_0011);
        assert!(trb.cycle(), "bit 0 of 0x11");
        assert_eq!(trb.trb_type(), 0xEEFF_0011 & (0x3F << TYPE_SHIFT));

        // The event decoders: completion code, residual, slot and endpoint ids.
        let event = Trb::new(
            0x0050_1230,
            0x0500_0000 | 0x37,
            (7 << 24) | (3 << 16) | TYPE_TRANSFER_EVENT | CYCLE,
        );
        assert_eq!(event.completion_code(), 0x05);
        assert_eq!(event.residual(), 0x37);
        assert_eq!(event.slot_id(), 7);
        assert_eq!(event.endpoint_id(), 3);
        assert_eq!(event.trb_type(), TYPE_TRANSFER_EVENT);
        assert!(event.cycle());
        // The residual field is status bits 23:0: the legal maximum 10000h needs bit 16, and
        // the field's upper bits decode too.
        let wide = Trb::new(0, 0xAB00_0000 | 0x1_0000, TYPE_TRANSFER_EVENT | CYCLE);
        assert_eq!(wide.residual(), 0x1_0000);
        let wider = Trb::new(0, 0x00FF_FFFF, TYPE_TRANSFER_EVENT | CYCLE);
        assert_eq!(wider.residual(), 0xFF_FFFF);
        let port_event = Trb::new(0x0400_0000, 0x0100_0000, TYPE_PORT_STATUS_CHANGE | CYCLE);
        assert_eq!(port_event.port_id(), 4);
        assert_eq!(port_event.completion_code(), 1);
    }

    /// The cycle bit is set and cleared without disturbing the other control bits.
    #[test]
    fn with_cycle_sets_only_the_cycle_bit() {
        let trb = Trb::new(0, 0, TYPE_NORMAL | IOC);
        assert!(!trb.cycle());
        let set = trb.with_cycle(true);
        assert!(set.cycle());
        assert_eq!(set.control() & !CYCLE, trb.control());
        assert!(!set.with_cycle(false).cycle());
        assert_eq!(set.with_cycle(false), trb);
    }

    /// The transfer TRB builders pin the framing a control transfer goes out with: the SETUP
    /// packet as immediate data with its transfer type, the data stage at its buffer with the
    /// ISP bit and direction, and the status stage with IOC and the opposite direction.
    #[test]
    fn the_control_transfer_trbs_pin_their_framing() {
        let packet: [u8; 8] = [0x80, 0x06, 0x00, 0x01, 0x00, 0x00, 0x12, 0x00];
        let setup = setup_stage(&packet, TRT_IN);
        assert_eq!(setup.parameter(), u64::from_le_bytes(packet));
        assert_eq!(setup.status(), 8);
        assert_eq!(setup.trb_type(), TYPE_SETUP);
        assert_ne!(setup.control() & IDT, 0, "immediate data");
        assert_eq!(setup.control() & (3 << 16), TRT_IN);

        let data = data_stage(0x0060_0000, 0x12, true);
        assert_eq!(data.parameter(), 0x0060_0000);
        assert_eq!(data.status(), 0x12);
        assert_eq!(data.trb_type(), TYPE_DATA);
        assert_ne!(data.control() & ISP, 0, "interrupt on short packet");
        assert_eq!(data.control() & (1 << 16), DIR_IN);
        assert_eq!(
            data_stage(0x0060_0000, 0x12, false).control() & (1 << 16),
            DIR_OUT
        );

        // The status stage's direction is the opposite of the data stage's.
        let status = status_stage(false);
        assert_eq!(status.trb_type(), TYPE_STATUS);
        assert_ne!(status.control() & IOC, 0);
        assert_eq!(status.control() & (1 << 16), DIR_OUT);
        assert_eq!(status_stage(true).control() & (1 << 16), DIR_IN);

        // A control transfer without a data stage: no transfer type, status stage IN.
        let setup = setup_stage(&packet, TRT_NONE);
        assert_eq!(setup.control() & (3 << 16), TRT_NONE);

        // A normal TRB: the buffer and length, IOC always, ISP and the direction for IN.
        let normal = normal_stage(0x0060_0000, 0x400, true);
        assert_eq!(normal.parameter(), 0x0060_0000);
        assert_eq!(normal.status(), 0x400);
        assert_eq!(normal.trb_type(), TYPE_NORMAL);
        assert_ne!(normal.control() & IOC, 0);
        assert_ne!(normal.control() & ISP, 0, "interrupt on short packet");
        assert_eq!(normal.control() & (1 << 16), DIR_IN);
        let out = normal_stage(0x0060_0000, 0x400, false);
        assert_eq!(out.control() & ISP, 0, "no short packets OUT");
        assert_eq!(out.control() & (1 << 16), DIR_OUT);
        assert_ne!(out.control() & IOC, 0);
    }

    /// The command builders pin the slot id, endpoint id and flag positions the controller
    /// reads them from.
    #[test]
    fn the_command_builders_pin_their_fields() {
        let link_trb = link(0x0050_0000, true);
        assert_eq!(link_trb.parameter(), 0x0050_0000);
        assert_eq!(link_trb.trb_type(), TYPE_LINK);
        assert_ne!(link_trb.control() & TOGGLE_CYCLE, 0);
        assert!(link_trb.cycle());
        assert!(!link(0x0050_0000, false).cycle());

        assert_eq!(enable_slot().trb_type(), TYPE_ENABLE_SLOT);
        assert_eq!(noop_command().trb_type(), TYPE_NOOP_COMMAND);

        let disable = disable_slot(5);
        assert_eq!(disable.trb_type(), TYPE_DISABLE_SLOT);
        assert_eq!(disable.slot_id(), 5);

        let address = address_device(0x0060_0000, 3, true);
        assert_eq!(address.parameter(), 0x0060_0000);
        assert_eq!(address.trb_type(), TYPE_ADDRESS_DEVICE);
        assert_eq!(address.slot_id(), 3);
        assert_ne!(address.control() & BSR, 0, "block set address request");
        assert_eq!(address_device(0x0060_0000, 3, false).control() & BSR, 0);

        let configure = configure_endpoint(0x0060_0000, 3);
        assert_eq!(configure.parameter(), 0x0060_0000);
        assert_eq!(configure.trb_type(), TYPE_CONFIGURE_ENDPOINT);
        assert_eq!(configure.slot_id(), 3);

        let stop = stop_endpoint(2, 1);
        assert_eq!(stop.trb_type(), TYPE_STOP_ENDPOINT);
        assert_eq!(stop.slot_id(), 2);
        assert_eq!(stop.endpoint_id(), 1);

        let dequeue = set_dequeue(0x0070_0040, true, 2, 1);
        assert_eq!(dequeue.trb_type(), TYPE_SET_DEQUEUE);
        assert_eq!(dequeue.parameter(), 0x0070_0041, "the DCS bit rides bit 0");
        assert_eq!(dequeue.slot_id(), 2);
        assert_eq!(dequeue.endpoint_id(), 1);
        assert_eq!(
            set_dequeue(0x0070_0040, false, 2, 1).parameter(),
            0x0070_0040
        );
    }

    /// The completion codes are the spec's values, distinct from each other.
    #[test]
    fn the_completion_codes_are_the_specs() {
        assert_eq!(CC_SUCCESS, 1);
        assert_eq!(CC_TRANSACTION_ERROR, 4);
        assert_eq!(CC_STALL, 6);
        assert_eq!(CC_SHORT, 13);
        assert_eq!(CC_CONTEXT_STATE, 19);
        assert_eq!(CC_COMMAND_RING_STOPPED, 24);
        assert_eq!(CC_STOPPED, 26);
    }
}
