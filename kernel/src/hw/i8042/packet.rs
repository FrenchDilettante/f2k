//! The PS/2 mouse's packets, assembled from its bytes as i8042prt's mouse service routine
//! assembles them, and the MOUSE_INPUT_DATA record each one makes.
//!
//! A packet is 3 bytes, 4 from a wheel mouse (one that answered the IntelliMouse knock with ID 3):
//!
//! - byte 0: the left, right and middle buttons (bits 0-2), bit 3 always set, the X and Y signs
//!   (bits 4 and 5), the X and Y overflows (bits 6 and 7);
//! - bytes 1 and 2: X and Y's low 8 bits (9-bit two's complement with their signs), Y growing
//!   upward;
//! - byte 3 (wheel): the wheel's turn, a signed byte, negative away from the user.
//!
//! The assembler keeps step with the mouse by two rules, i8042prt's: a byte that should start a
//! packet but lacks bit 3 is dropped (a lost byte put the stream out of step: the next bytes are
//! passed over until one can start a packet), and a packet whose next byte comes more than a
//! second after its last (MouseSynchIn's default) is started over from that byte.
//!
//! The record ([`MouseInputData`]): a relative move, Y flipped to grow downward; an overflowing
//! axis moves by the most a packet can carry in its sign's direction (+255 or -256); each button
//! whose state changed since the last packet its DOWN or UP flag; a wheel turn MOUSE_WHEEL, its
//! delta WHEEL_DELTA a notch, positive away from the user; RawButtons the packet's button bits.

use crate::input::mouclass::{
    MouseInputData,
    MOUSE_LEFT_BUTTON_DOWN,
    MOUSE_MIDDLE_BUTTON_DOWN,
    MOUSE_MOVE_RELATIVE,
    MOUSE_RIGHT_BUTTON_DOWN,
    MOUSE_WHEEL,
    WHEEL_DELTA,
};

/// Byte 0's bits.
pub const LEFT: u8 = 1 << 0;
pub const RIGHT: u8 = 1 << 1;
pub const MIDDLE: u8 = 1 << 2;
pub const ALWAYS_SET: u8 = 1 << 3;
pub const X_SIGN: u8 = 1 << 4;
pub const Y_SIGN: u8 = 1 << 5;
pub const X_OVERFLOW: u8 = 1 << 6;
pub const Y_OVERFLOW: u8 = 1 << 7;

/// The most an overflowing axis moves: MOUSE_MAXIMUM_POSITIVE_DELTA and its negative.
const MAXIMUM_POSITIVE: i32 = 0xFF;
const MAXIMUM_NEGATIVE: i32 = -0x100;

/// How long a packet's bytes may stand apart (100 ns units): one second, MouseSynchIn's default.
pub const SYNCH_100NS: u64 = 10_000_000;

/// The buttons in byte 0, each with its DOWN flag (its UP flag is the next bit).
const BUTTONS: [(u8, u16); 3] = [
    (LEFT, MOUSE_LEFT_BUTTON_DOWN),
    (RIGHT, MOUSE_RIGHT_BUTTON_DOWN),
    (MIDDLE, MOUSE_MIDDLE_BUTTON_DOWN),
];

/// The packet under way, and what the last one left.
pub struct Packets {
    bytes: [u8; 4],
    /// The bytes the packet under way holds.
    count: usize,
    /// 3, or 4 for a wheel mouse.
    size: usize,
    /// When the packet's last byte came (100 ns units).
    last: u64,
    /// The buttons the last packet held.
    buttons: u8,
    /// Bytes passed over to get back in step.
    resyncs: u32,
}

impl Packets {
    /// The assembler for a mouse with a wheel (`wheel`: 4-byte packets) or without.
    pub const fn new(wheel: bool) -> Self {
        Packets {
            bytes: [0; 4],
            count: 0,
            size: if wheel { 4 } else { 3 },
            last: 0,
            buttons: 0,
            resyncs: 0,
        }
    }

    /// Bytes passed over to get back in step so far.
    pub fn resyncs(&self) -> u32 {
        self.resyncs
    }

    /// The packet's bytes, once [`Packets::take`] completed one (the `mouse-smoke` diagnostic's).
    #[cfg_attr(not(any(test, feature = "mouse-smoke")), allow(dead_code))]
    pub fn bytes(&self) -> &[u8] {
        &self.bytes[..self.size]
    }

    /// The mouse's byte `byte`, come at `now` (100 ns units): the record a packet it completes
    /// makes.
    pub fn take(&mut self, byte: u8, now: u64) -> Option<MouseInputData> {
        if self.count > 0 && now.wrapping_sub(self.last) > SYNCH_100NS {
            self.count = 0;
        }
        self.last = now;
        if self.count == 0 && byte & ALWAYS_SET == 0 {
            self.resyncs = self.resyncs.wrapping_add(1);
            return None;
        }
        self.bytes[self.count] = byte;
        self.count += 1;
        if self.count < self.size {
            return None;
        }
        self.count = 0;
        Some(self.record())
    }

    /// The record the complete packet makes (see the module's description).
    fn record(&mut self) -> MouseInputData {
        let [first, x, y, z] = self.bytes;
        let axis =
            |low: u8, sign: u8, overflow: u8| match (first & overflow != 0, first & sign != 0) {
                (true, false) => MAXIMUM_POSITIVE,
                (true, true) => MAXIMUM_NEGATIVE,
                (false, false) => i32::from(low),
                (false, true) => i32::from(low) - 0x100,
            };
        let buttons = first & (LEFT | RIGHT | MIDDLE);
        let changed = buttons ^ self.buttons;
        self.buttons = buttons;
        let mut button_flags = BUTTONS
            .iter()
            .filter(|&&(bit, _)| changed & bit != 0)
            .fold(0, |flags, &(bit, down)| {
                flags | if buttons & bit != 0 { down } else { down << 1 }
            });
        let mut button_data = 0;
        if self.size == 4 && z != 0 {
            button_flags |= MOUSE_WHEEL;
            button_data = (-i16::from(z as i8)).saturating_mul(WHEEL_DELTA) as u16;
        }
        MouseInputData {
            unit_id: 0,
            flags: MOUSE_MOVE_RELATIVE,
            button_flags,
            button_data,
            raw_buttons: u32::from(buttons),
            last_x: axis(x, X_SIGN, X_OVERFLOW),
            last_y: -axis(y, Y_SIGN, Y_OVERFLOW),
            extra_information: 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::vec::Vec;

    use super::*;
    use crate::input::mouclass::{MOUSE_LEFT_BUTTON_UP, MOUSE_RIGHT_BUTTON_UP};

    /// Feed `bytes` at `now`: the records completed.
    fn feed(packets: &mut Packets, bytes: &[u8], now: u64) -> Vec<MouseInputData> {
        bytes.iter().filter_map(|&b| packets.take(b, now)).collect()
    }

    /// A 3-byte packet: the motion sign-extended from 9 bits, Y flipped to grow downward.
    #[test]
    fn a_packet_moves_by_its_signed_motion_y_flipped() {
        let mut packets = Packets::new(false);
        let records = feed(&mut packets, &[ALWAYS_SET, 5, 3], 0);
        assert_eq!((records[0].last_x, records[0].last_y), (5, -3));
        assert_eq!(records[0].flags, MOUSE_MOVE_RELATIVE);
        let records = feed(&mut packets, &[ALWAYS_SET | X_SIGN | Y_SIGN, 0xFB, 0xFE], 0);
        assert_eq!((records[0].last_x, records[0].last_y), (-5, 2));
        let records = feed(&mut packets, &[ALWAYS_SET | X_SIGN, 0x00, 0xFF], 0);
        assert_eq!((records[0].last_x, records[0].last_y), (-256, -255));
        assert_eq!(records[0].button_flags, 0);
    }

    /// An overflowing axis moves by the most a packet carries, in its sign's direction.
    #[test]
    fn an_overflowing_axis_moves_by_the_most_a_packet_carries() {
        let mut packets = Packets::new(false);
        let first = ALWAYS_SET | X_OVERFLOW | Y_OVERFLOW | Y_SIGN;
        let records = feed(&mut packets, &[first, 0x10, 0x10], 0);
        assert_eq!((records[0].last_x, records[0].last_y), (255, 256));
    }

    /// The buttons: a transition is reported once, down when pressed, up when released; a button
    /// held is not reported again; RawButtons is the packet's bits.
    #[test]
    fn button_transitions_are_reported_once() {
        let mut packets = Packets::new(false);
        let press = feed(&mut packets, &[ALWAYS_SET | LEFT | RIGHT, 0, 0], 0);
        assert_eq!(
            press[0].button_flags,
            MOUSE_LEFT_BUTTON_DOWN | MOUSE_RIGHT_BUTTON_DOWN
        );
        assert_eq!(press[0].raw_buttons, u32::from(LEFT | RIGHT));
        let held = feed(&mut packets, &[ALWAYS_SET | LEFT | RIGHT, 1, 0], 0);
        assert_eq!(held[0].button_flags, 0);
        let release = feed(&mut packets, &[ALWAYS_SET | RIGHT | MIDDLE, 0, 0], 0);
        assert_eq!(
            release[0].button_flags,
            MOUSE_LEFT_BUTTON_UP | MOUSE_MIDDLE_BUTTON_DOWN
        );
        let all_up = feed(&mut packets, &[ALWAYS_SET, 0, 0], 0);
        assert_eq!(
            all_up[0].button_flags,
            MOUSE_RIGHT_BUTTON_UP | crate::input::mouclass::MOUSE_MIDDLE_BUTTON_UP
        );
    }

    /// A wheel mouse's 4-byte packets: a turn toward the user (positive) is a negative delta, one
    /// away a positive one, WHEEL_DELTA a notch; no turn, no MOUSE_WHEEL.
    #[test]
    fn a_wheel_packet_turns_the_wheel() {
        let mut packets = Packets::new(true);
        assert!(
            feed(&mut packets, &[ALWAYS_SET, 0, 0], 0).is_empty(),
            "4 bytes"
        );
        let toward = packets.take(1, 0).unwrap();
        assert_eq!(toward.button_flags, MOUSE_WHEEL);
        assert_eq!(toward.button_data as i16, -WHEEL_DELTA);
        let away = feed(&mut packets, &[ALWAYS_SET, 0, 0, 0xFE], 0);
        assert_eq!(away[0].button_data as i16, 2 * WHEEL_DELTA);
        let still = feed(&mut packets, &[ALWAYS_SET, 4, 0, 0], 0);
        assert_eq!((still[0].button_flags, still[0].last_x), (0, 4));
        assert_eq!(packets.bytes(), [ALWAYS_SET, 4, 0, 0]);
    }

    /// A lost byte: the packet it broke takes the next packet's first byte, which completes it
    /// out of step; bytes that cannot start a packet (bit 3 clear) are passed over until one can.
    #[test]
    fn a_lost_byte_is_resynchronised_on_bit_three() {
        let mut packets = Packets::new(false);
        // A packet's first byte lost: its motion bytes (bit 3 clear) are passed over.
        assert!(feed(&mut packets, &[0x05, 0x03], 0).is_empty());
        assert_eq!(packets.resyncs(), 2);
        let records = feed(&mut packets, &[ALWAYS_SET | LEFT, 7, 0], 0);
        assert_eq!(records.len(), 1);
        assert_eq!(
            (records[0].last_x, records[0].button_flags),
            (7, MOUSE_LEFT_BUTTON_DOWN)
        );
    }

    /// A packet whose bytes stand more than a second apart is started over from the late byte.
    #[test]
    fn a_stale_partial_packet_is_started_over() {
        let mut packets = Packets::new(false);
        assert!(feed(&mut packets, &[ALWAYS_SET, 9], 0).is_empty());
        let late = SYNCH_100NS + 1;
        let records = feed(&mut packets, &[ALWAYS_SET, 2, 1], late);
        assert_eq!(records.len(), 1);
        assert_eq!((records[0].last_x, records[0].last_y), (2, -1));
        // Within the second, a packet's bytes stay together.
        assert!(feed(&mut packets, &[ALWAYS_SET, 3], late + 1).is_empty());
        assert_eq!(packets.take(0, late + SYNCH_100NS).unwrap().last_x, 3);
    }
}
