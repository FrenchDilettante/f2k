//! The boot-protocol report decoders: the 8-byte keyboard report (modifier bitmap, reserved
//! byte, six-key array) into key event records, and the mouse report (buttons, X, Y, wheel) into
//! button transitions and motion. The shipped US layout answers the virtual key and character;
//! the decoder owns the previous report and the live toggles, so each report becomes its
//! transitions. Host-tested against fake reports.

use rtl::console::input::{
    KeyEventRecord,
    CAPSLOCK_ON,
    ENHANCED_KEY,
    LEFT_ALT_PRESSED,
    LEFT_CTRL_PRESSED,
    NUMLOCK_ON,
    RIGHT_ALT_PRESSED,
    RIGHT_CTRL_PRESSED,
    SCROLLLOCK_ON,
    SHIFT_PRESSED,
};
use rtl::console::layout::{
    Origin,
    ALT,
    CAPS_LOCK,
    CTRL,
    NUM_LOCK,
    SCROLL_LOCK,
    SHIFT,
    US,
    VK_ADD,
    VK_APPS,
    VK_BACK,
    VK_CANCEL,
    VK_CAPITAL,
    VK_CONTROL,
    VK_DECIMAL,
    VK_DELETE,
    VK_DIVIDE,
    VK_DOWN,
    VK_END,
    VK_ESCAPE,
    VK_F1,
    VK_HOME,
    VK_INSERT,
    VK_LCONTROL,
    VK_LEFT,
    VK_LMENU,
    VK_LSHIFT,
    VK_LWIN,
    VK_MENU,
    VK_MULTIPLY,
    VK_NEXT,
    VK_NUMLOCK,
    VK_NUMPAD0,
    VK_NUMPAD1,
    VK_OEM_1,
    VK_OEM_102,
    VK_OEM_2,
    VK_OEM_3,
    VK_OEM_4,
    VK_OEM_5,
    VK_OEM_6,
    VK_OEM_7,
    VK_OEM_COMMA,
    VK_OEM_MINUS,
    VK_OEM_PERIOD,
    VK_OEM_PLUS,
    VK_PAUSE,
    VK_PRIOR,
    VK_RCONTROL,
    VK_RETURN,
    VK_RIGHT,
    VK_RMENU,
    VK_RSHIFT,
    VK_RWIN,
    VK_SCROLL,
    VK_SHIFT,
    VK_SNAPSHOT,
    VK_SPACE,
    VK_SUBTRACT,
    VK_TAB,
    VK_UP,
};

use super::{MOUSE_REPORT_MIN, REPORT_BYTES, ROLLOVER};

// --- The boot keyboard report
// ---------------------------------------------------------------------

/// The modifier bitmap's bits, and the virtual key each names (the report's byte 0).
const MODIFIER_VKS: [u8; 8] = [
    VK_LCONTROL,
    VK_LSHIFT,
    VK_LMENU,
    VK_LWIN,
    VK_RCONTROL,
    VK_RSHIFT,
    VK_RMENU,
    VK_RWIN,
];

/// The HID usage IDs of the eight modifiers (LeftControl 0xE0 through RightGUI 0xE7): the scan
/// code a modifier's record carries, like every other key's record carrying its usage — not the
/// side-specific virtual key.
const MODIFIER_USAGE_BASE: u8 = 0xE0;

/// The virtual key a keycode (HID usage ID, keyboard/keypad page) names on the shipped US
/// layout; 0 for one that is no key (the reserved and error codes included).
const fn usage_vk(usage: u8) -> u8 {
    match usage {
        0x04..=0x1D => b'A' + (usage - 0x04), // A-Z
        0x1E..=0x26 => b'1' + (usage - 0x1E), // 1-9
        0x27 => b'0',
        0x28 => VK_RETURN,
        0x29 => VK_ESCAPE,
        0x2A => VK_BACK,
        0x2B => VK_TAB,
        0x2C => VK_SPACE,
        0x2D => VK_OEM_MINUS,
        0x2E => VK_OEM_PLUS,
        0x2F => VK_OEM_4,
        0x30 => VK_OEM_6,
        0x31 => VK_OEM_5,
        0x32 => VK_OEM_102,
        0x33 => VK_OEM_1,
        0x34 => VK_OEM_7,
        0x35 => VK_OEM_3,
        0x36 => VK_OEM_COMMA,
        0x37 => VK_OEM_PERIOD,
        0x38 => VK_OEM_2,
        0x39 => VK_CAPITAL,
        0x3A..=0x45 => VK_F1 + (usage - 0x3A), // F1-F12
        0x46 => VK_SNAPSHOT,
        0x47 => VK_SCROLL,
        0x48 => VK_PAUSE,
        0x49 => VK_INSERT,
        0x4A => VK_HOME,
        0x4B => VK_PRIOR,
        0x4C => VK_DELETE,
        0x4D => VK_END,
        0x4E => VK_NEXT,
        0x4F => VK_RIGHT,
        0x50 => VK_LEFT,
        0x51 => VK_DOWN,
        0x52 => VK_UP,
        0x53 => VK_NUMLOCK,
        0x54 => VK_DIVIDE,
        0x55 => VK_MULTIPLY,
        0x56 => VK_SUBTRACT,
        0x57 => VK_ADD,
        0x58 => VK_RETURN,                          // keypad Enter
        0x59..=0x61 => VK_NUMPAD1 + (usage - 0x59), // keypad 1-9
        0x62 => VK_NUMPAD0,
        0x63 => VK_DECIMAL,
        0x65 => VK_APPS,
        _ => 0,
    }
}

/// The virtual key a record names for a modifier: the generic Shift, Ctrl or Alt, the side
/// living in the control-key state.
const fn record_key(vk: u8) -> u8 {
    match vk {
        VK_LSHIFT | VK_RSHIFT => VK_SHIFT,
        VK_LCONTROL | VK_RCONTROL => VK_CONTROL,
        VK_LMENU | VK_RMENU => VK_MENU,
        other => other,
    }
}

/// The boot keyboard report decoder: the previous report's modifier bitmap and key array, and
/// the live toggles, so each report becomes its transitions as key event records.
#[derive(Clone, Debug)]
pub struct KbdDecoder {
    /// The previous report's modifier bitmap.
    mods: u8,
    /// The previous report's six-key array.
    keys: [u8; 6],
    /// The live toggles ([`CAPS_LOCK`], [`NUM_LOCK`], [`SCROLL_LOCK`]).
    toggles: u8,
}

impl KbdDecoder {
    /// A fresh decoder: no modifiers, no keys, the boot's toggles.
    pub const fn new() -> Self {
        KbdDecoder {
            mods: 0,
            keys: [0; 6],
            toggles: 0,
        }
    }

    /// Decode one boot keyboard input report (8 bytes: modifier bitmap, reserved, six
    /// keycodes), handing each transition's record to `sink`: the modifier changes first,
    /// then the keys that went up, then the keys that came down. A rollover report (all six
    /// slots ErrorRollOver) changes nothing. A report shorter than 8 bytes is not a boot
    /// report: ignored.
    pub fn report(&mut self, report: &[u8], sink: &mut impl FnMut(KeyEventRecord)) {
        if report.len() < REPORT_BYTES {
            return;
        }
        let mods = report[0];
        let keys: [u8; 6] = report[2..8].try_into().unwrap();
        if keys.iter().all(|&key| key == ROLLOVER) {
            return;
        }
        // The modifier transitions are detected against the previous bitmap, but each record
        // carries the new one's state.
        let old_mods = core::mem::replace(&mut self.mods, mods);
        for bit in 0..8 {
            let down = mods & (1 << bit) != 0;
            if down != (old_mods & (1 << bit) != 0) {
                self.emit_modifier(bit, down, sink);
            }
        }
        let previous = self.keys;
        for &key in &previous {
            if key != 0 && !keys.contains(&key) {
                self.emit_key(key, false, sink);
            }
        }
        for &key in &keys {
            if key != 0 && !previous.contains(&key) {
                self.emit_key(key, true, sink);
            }
        }
        self.keys = keys;
    }

    /// One modifier's transition: the record names the generic key, the state says the side, and
    /// the scan code carries the modifier's HID usage (0xE0+bit), like every other key carries
    /// its usage.
    fn emit_modifier(&mut self, bit: u8, down: bool, sink: &mut impl FnMut(KeyEventRecord)) {
        let vk = MODIFIER_VKS[bit as usize];
        let enhanced = matches!(bit, 3 | 4 | 5 | 6 | 7); // the right-hand keys and the GUI keys
        sink(self.record(record_key(vk), MODIFIER_USAGE_BASE + bit, down, enhanced, 0));
    }

    /// One keycode's transition: the shipped US layout answers the virtual key (its
    /// conversions applied) and the character; a toggle key flips its toggle on its first
    /// keydown.
    fn emit_key(&mut self, usage: u8, down: bool, sink: &mut impl FnMut(KeyEventRecord)) {
        let mut vk = usage_vk(usage);
        if vk == 0 {
            return;
        }
        let mods = self.layout_mods();
        // Ctrl+Pause is Break, as the PC keyboard's E0 46 reports it.
        if mods & CTRL != 0 && vk == VK_PAUSE {
            vk = VK_CANCEL;
        }
        let reported = record_key(US.virtual_key(Origin::E0, vk, mods, self.toggles));
        let ch = if down {
            US.character(reported, mods, self.toggles)
        } else {
            0
        };
        if down {
            match reported {
                VK_CAPITAL => self.toggles ^= CAPS_LOCK,
                VK_NUMLOCK => self.toggles ^= NUM_LOCK,
                VK_SCROLL => self.toggles ^= SCROLL_LOCK,
                _ => {}
            }
        }
        // The gray navigation block, the keypad's Enter and Divide, Print Screen: enhanced keys.
        let enhanced = matches!(usage, 0x46 | 0x49..=0x52 | 0x54 | 0x58);
        sink(self.record(reported, usage, down, enhanced, ch));
    }

    /// One record: the live control-key state from the modifier bitmap and the toggles.
    fn record(&self, vk: u8, scan: u8, down: bool, enhanced: bool, ch: u16) -> KeyEventRecord {
        KeyEventRecord {
            key_down: u32::from(down),
            repeat_count: 1,
            virtual_key_code: u16::from(vk),
            virtual_scan_code: u16::from(scan),
            char: if down { ch } else { 0 },
            control_key_state: self.control_key_state(enhanced),
        }
    }

    /// The modifier bits as the layout reads them (Shift, Ctrl, Alt from either side).
    fn layout_mods(&self) -> u8 {
        let mut mods = 0;
        if self.mods & (0x02 | 0x20) != 0 {
            mods |= SHIFT;
        }
        if self.mods & (0x01 | 0x10) != 0 {
            mods |= CTRL;
        }
        if self.mods & (0x04 | 0x40) != 0 {
            mods |= ALT;
        }
        mods
    }

    /// The control-key state the live modifier bitmap and toggles give.
    fn control_key_state(&self, enhanced: bool) -> u32 {
        let mut state = 0;
        if self.mods & 0x01 != 0 {
            state |= LEFT_CTRL_PRESSED;
        }
        if self.mods & (0x02 | 0x20) != 0 {
            state |= SHIFT_PRESSED;
        }
        if self.mods & 0x04 != 0 {
            state |= LEFT_ALT_PRESSED;
        }
        if self.mods & 0x10 != 0 {
            state |= RIGHT_CTRL_PRESSED;
        }
        if self.mods & 0x40 != 0 {
            state |= RIGHT_ALT_PRESSED;
        }
        if self.toggles & CAPS_LOCK != 0 {
            state |= CAPSLOCK_ON;
        }
        if self.toggles & NUM_LOCK != 0 {
            state |= NUMLOCK_ON;
        }
        if self.toggles & SCROLL_LOCK != 0 {
            state |= SCROLLLOCK_ON;
        }
        if enhanced {
            state |= ENHANCED_KEY;
        }
        state
    }
}

// --- The boot mouse report
// ------------------------------------------------------------------------

/// One decoded boot mouse report: the buttons' transitions and raw state, and the motion.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MouseEvent {
    /// The MOUSE_*_BUTTON_* transitions (and MOUSE_WHEEL when the wheel turned).
    pub button_flags: u16,
    /// The buttons' raw state as the device reports it (bit 0 left, 1 right, 2 middle).
    pub buttons: u8,
    /// The X delta, signed.
    pub dx: i8,
    /// The Y delta, signed.
    pub dy: i8,
    /// The wheel's delta in notches, signed.
    pub wheel: i8,
}

/// The boot mouse report decoder: the previous buttons' state, so each report becomes its
/// button transitions.
#[derive(Clone, Debug)]
pub struct MouseDecoder {
    buttons: u8,
}

impl MouseDecoder {
    /// A fresh decoder: no buttons down.
    pub const fn new() -> Self {
        MouseDecoder { buttons: 0 }
    }

    /// Decode one boot mouse report (buttons bitmap, X, Y, an optional wheel byte). None when
    /// nothing changed: no button transition, no motion, no wheel.
    pub fn report(&mut self, report: &[u8]) -> Option<MouseEvent> {
        use crate::input::mouclass::{
            MOUSE_LEFT_BUTTON_DOWN,
            MOUSE_LEFT_BUTTON_UP,
            MOUSE_MIDDLE_BUTTON_DOWN,
            MOUSE_MIDDLE_BUTTON_UP,
            MOUSE_RIGHT_BUTTON_DOWN,
            MOUSE_RIGHT_BUTTON_UP,
            MOUSE_WHEEL,
        };
        if report.len() < MOUSE_REPORT_MIN {
            return None;
        }
        let buttons = report[0] & 0x07;
        let dx = report[1] as i8;
        let dy = report[2] as i8;
        let wheel = report.get(3).map(|&byte| byte as i8).unwrap_or(0);
        const TRANSITIONS: [(u8, u16, u16); 3] = [
            (0x01, MOUSE_LEFT_BUTTON_DOWN, MOUSE_LEFT_BUTTON_UP),
            (0x02, MOUSE_RIGHT_BUTTON_DOWN, MOUSE_RIGHT_BUTTON_UP),
            (0x04, MOUSE_MIDDLE_BUTTON_DOWN, MOUSE_MIDDLE_BUTTON_UP),
        ];
        let mut button_flags = 0u16;
        for &(bit, down, up) in &TRANSITIONS {
            if buttons & bit != 0 && self.buttons & bit == 0 {
                button_flags |= down;
            }
            if buttons & bit == 0 && self.buttons & bit != 0 {
                button_flags |= up;
            }
        }
        if wheel != 0 {
            button_flags |= MOUSE_WHEEL;
        }
        self.buttons = buttons;
        (button_flags != 0 || dx != 0 || dy != 0).then_some(MouseEvent {
            button_flags,
            buttons,
            dx,
            dy,
            wheel,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::vec::Vec;

    use super::*;
    use crate::hw::usb::hid::{MOUSE_REPORT_MIN, REPORT_BYTES, ROLLOVER};
    // --- The keyboard report decoder
    // ----------------------------------------------------------------

    /// Decode a report into the records it hands to the sink.
    fn decode(decoder: &mut KbdDecoder, report: &[u8; REPORT_BYTES]) -> Vec<KeyEventRecord> {
        let mut records = Vec::new();
        decoder.report(report, &mut |record| records.push(record));
        records
    }

    /// A key's press and release: one keydown with the US layout's character, then a keyup
    /// with none; an unchanged report produces nothing.
    #[test]
    fn a_key_press_and_release_decode_to_down_and_up() {
        let mut decoder = KbdDecoder::new();
        let press = [0x00, 0x00, 0x04, 0x00, 0x00, 0x00, 0x00, 0x00]; // 'a'
        let records = decode(&mut decoder, &press);
        assert_eq!(records.len(), 1);
        assert_eq!(
            records[0],
            KeyEventRecord {
                key_down: 1,
                repeat_count: 1,
                virtual_key_code: 0x41,
                virtual_scan_code: 0x04,
                char: u16::from(b'a'),
                control_key_state: 0,
            }
        );
        assert!(
            decode(&mut decoder, &press).is_empty(),
            "no transition, no records"
        );
        let release = [0x00; REPORT_BYTES];
        let records = decode(&mut decoder, &release);
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].key_down, 0);
        assert_eq!(records[0].virtual_key_code, 0x41);
        assert_eq!(records[0].char, 0, "a keyup carries no character");
    }

    /// Two keys in one report, then one released: the keyup comes for the released one; six
    /// keys at once all decode.
    #[test]
    fn the_six_key_slots_and_the_key_up_transitions_decode() {
        let mut decoder = KbdDecoder::new();
        let both = [0x00, 0x00, 0x04, 0x05, 0x00, 0x00, 0x00, 0x00]; // a, b
        assert_eq!(decode(&mut decoder, &both).len(), 2);
        let only_b = [0x00, 0x00, 0x00, 0x05, 0x00, 0x00, 0x00, 0x00];
        let records = decode(&mut decoder, &only_b);
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].key_down, 0);
        assert_eq!(records[0].virtual_scan_code, 0x04, "a went up");
        let six = [0x00, 0x00, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09];
        let records = decode(&mut decoder, &six);
        assert_eq!(
            records
                .iter()
                .filter(|r| r.key_down != 0)
                .map(|r| r.virtual_scan_code)
                .collect::<Vec<_>>(),
            // 'b' (0x05) was already down in the previous report: only five keydowns.
            [0x04, 0x06, 0x07, 0x08, 0x09]
        );
    }

    /// The modifier bitmap: Left Shift's press reports the generic VK_SHIFT with SHIFT_PRESSED
    /// set, and the key pressed with it is capitalized; Right Ctrl reports VK_CONTROL with
    /// RIGHT_CTRL_PRESSED. Ctrl+C's keydown carries its control character (0x03), which is
    /// what the console's Ctrl+C check reads.
    #[test]
    fn the_modifier_bitmap_maps_to_the_records() {
        use rtl::console::input::{is_break, is_ctrl_c};
        let mut decoder = KbdDecoder::new();
        // Left Shift down + 'a' in one report.
        let report = [0x02, 0x00, 0x04, 0x00, 0x00, 0x00, 0x00, 0x00];
        let records = decode(&mut decoder, &report);
        assert_eq!(records.len(), 2);
        assert_eq!(records[0].virtual_key_code, 0x10, "VK_SHIFT");
        assert_eq!(
            records[0].virtual_scan_code, 0xE1,
            "Left Shift's scan code is its HID usage, not the side-specific vk"
        );
        assert_eq!(records[0].control_key_state, SHIFT_PRESSED);
        assert_eq!(records[1].virtual_key_code, 0x41);
        assert_eq!(records[1].char, u16::from(b'A'), "shifted");
        assert_eq!(records[1].control_key_state, SHIFT_PRESSED);
        // Shift released: one keyup, SHIFT_PRESSED gone from the state.
        let records = decode(&mut decoder, &[0x00, 0x00, 0x04, 0, 0, 0, 0, 0]);
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].virtual_key_code, 0x10);
        assert_eq!(records[0].virtual_scan_code, 0xE1);
        assert_eq!(records[0].key_down, 0);
        assert_eq!(records[0].control_key_state, 0);
        // Ctrl+C: Left Ctrl down + 'c' down in one report ('a' still down goes up first);
        // the 'c' record carries 0x03.
        let report = [0x01, 0x00, 0x06, 0x00, 0x00, 0x00, 0x00, 0x00];
        let records = decode(&mut decoder, &report);
        assert_eq!(records.len(), 3);
        // Modifiers first, then the keyup ('a'), then the keydown ('c').
        assert_eq!(records[0].virtual_key_code, 0x11, "VK_CONTROL");
        assert_eq!(
            records[0].virtual_scan_code, 0xE0,
            "Left Control's HID usage"
        );
        assert_eq!(records[0].control_key_state, LEFT_CTRL_PRESSED);
        assert_eq!(records[1].key_down, 0, "a went up");
        assert!(
            is_ctrl_c(&records[2]),
            "the keydown carries the control character"
        );
        assert_eq!(records[2].char, 0x03);
        // Ctrl+Pause: the Pause key with Ctrl held reports VK_CANCEL (Break). ('c' is still
        // down from the earlier report, so its keyup comes after the modifiers, first.)
        let report = [0x01, 0x00, 0x48, 0x00, 0x00, 0x00, 0x00, 0x00];
        let records = decode(&mut decoder, &report);
        assert_eq!(records.len(), 2);
        assert_eq!(records[0].key_down, 0, "c went up");
        assert!(is_break(&records[1]), "Ctrl+Pause is the Break key");
        assert_eq!(records[1].virtual_key_code, u16::from(VK_CANCEL));
        // Left Ctrl released and Right Ctrl down (Pause still held goes up too): the generic
        // VK_CONTROL, RIGHT_CTRL_PRESSED on the right one, and the RightControl usage 0xE4 as
        // its scan code.
        let records = decode(&mut decoder, &[0x10, 0x00, 0x00, 0, 0, 0, 0, 0]);
        assert_eq!(records.len(), 3, "left ctrl up, right ctrl down, pause up");
        assert_eq!(records[0].key_down, 0);
        assert_eq!(records[0].virtual_key_code, 0x11);
        assert_eq!(records[0].virtual_scan_code, 0xE0);
        assert_eq!(records[1].virtual_key_code, 0x11, "generic VK_CONTROL");
        assert_eq!(
            records[1].virtual_scan_code, 0xE4,
            "RightControl's HID usage"
        );
        assert_eq!(
            records[1].control_key_state,
            RIGHT_CTRL_PRESSED | ENHANCED_KEY,
            "the right-hand modifier is an enhanced key"
        );
        assert_eq!(records[2].key_down, 0, "pause went up");
    }

    /// Rollover (all six slots ErrorRollOver) changes nothing — the held key stays down in the
    /// decoder's state, and the report after it still decodes against the pre-rollover one.
    #[test]
    fn rollover_is_ignored_and_the_state_survives_it() {
        let mut decoder = KbdDecoder::new();
        decode(&mut decoder, &[0x00, 0x00, 0x04, 0, 0, 0, 0, 0]); // 'a' down
        let rollover = [
            0x00, 0x00, ROLLOVER, ROLLOVER, ROLLOVER, ROLLOVER, ROLLOVER, ROLLOVER,
        ];
        assert!(decode(&mut decoder, &rollover).is_empty());
        // Still holding 'a' after the rollover: no records; releasing it then is one keyup.
        assert!(decode(&mut decoder, &[0x00, 0x00, 0x04, 0, 0, 0, 0, 0]).is_empty());
        let records = decode(&mut decoder, &[0x00; REPORT_BYTES]);
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].key_down, 0);
        assert_eq!(records[0].virtual_scan_code, 0x04);
    }

    /// Caps Lock flips on its keydown: the record itself carries CAPSLOCK_ON, and the next
    /// letter is capitalized. The gray Right arrow is an enhanced key.
    #[test]
    fn caps_lock_toggles_and_the_navigation_keys_are_enhanced() {
        let mut decoder = KbdDecoder::new();
        let records = decode(&mut decoder, &[0x00, 0x00, 0x39, 0, 0, 0, 0, 0]); // Caps Lock
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].virtual_key_code, u16::from(VK_CAPITAL));
        assert_eq!(records[0].control_key_state, CAPSLOCK_ON);
        // Caps Lock released and 'a' pressed in one report: the keyup first, then the
        // capitalized keydown.
        let records = decode(&mut decoder, &[0x00, 0x00, 0x04, 0, 0, 0, 0, 0]); // 'a'
        assert_eq!(records.len(), 2);
        assert_eq!(records[1].virtual_key_code, 0x41);
        assert_eq!(records[1].char, u16::from(b'A'), "caps locked");
        assert_eq!(records[1].control_key_state, CAPSLOCK_ON);
        // 'a' released and Right pressed: the arrow's record is the second one.
        let records = decode(&mut decoder, &[0x00, 0x00, 0x4F, 0, 0, 0, 0, 0]); // Right arrow
        assert_eq!(records.len(), 2);
        assert_eq!(records[1].virtual_key_code, u16::from(VK_RIGHT));
        assert_eq!(
            records[1].control_key_state,
            CAPSLOCK_ON | ENHANCED_KEY,
            "the gray block's keys are enhanced"
        );
    }

    // --- The mouse report decoder
    // -------------------------------------------------------------------

    /// The boot mouse report: buttons, signed X and Y deltas, the wheel; a report that changes
    /// nothing yields no event, and the button transitions are down/up pairs.
    #[test]
    fn the_mouse_report_decodes_buttons_and_deltas() {
        use crate::input::mouclass::{
            MOUSE_LEFT_BUTTON_DOWN,
            MOUSE_LEFT_BUTTON_UP,
            MOUSE_RIGHT_BUTTON_DOWN,
            MOUSE_WHEEL,
        };
        let mut decoder = MouseDecoder::new();
        // Left button down, move +5/-5.
        let event = decoder
            .report(&[0x01, 0x05, 0xFB])
            .expect("something changed");
        assert_eq!(event.button_flags, MOUSE_LEFT_BUTTON_DOWN);
        assert_eq!(event.buttons, 0x01);
        assert_eq!(event.dx, 5);
        assert_eq!(event.dy, -5, "the Y byte is signed");
        assert_eq!(event.wheel, 0);
        // Same buttons, no motion: nothing.
        assert_eq!(decoder.report(&[0x01, 0x00, 0x00]), None);
        // Left up, right down, wheel one notch up (4-byte report).
        let event = decoder
            .report(&[0x02, 0x00, 0x00, 0x01])
            .expect("buttons and wheel changed");
        assert_eq!(
            event.button_flags,
            MOUSE_LEFT_BUTTON_UP | MOUSE_RIGHT_BUTTON_DOWN | MOUSE_WHEEL
        );
        assert_eq!(event.wheel, 1);
        // A short report is not a mouse report.
        assert_eq!(decoder.report(&[0x01, 0x02]), None);
    }
}
