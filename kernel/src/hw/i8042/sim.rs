//! A simulated i8042 controller with a keyboard and a mouse behind it, for the host tests: the
//! status, data and command ports, the configuration byte, and the devices' answers as the
//! hardware contract describes them.
//!
//! The controller queues its answers and the devices' bytes at the data port in order, each marked
//! as the keyboard's or the mouse's; the status port shows a byte waiting while the queue holds
//! one (bit 5 set when it is the mouse's) and never shows the controller busy. An absent
//! controller reads 0xFF on every port (busy for ever). The keyboard acknowledges each byte it is
//! sent with 0xFA — the reset with 0xFA then its self-test's answer, the lights command with 0xFA
//! then the argument's 0xFA — unless it is told to ask for some bytes again (0xFE), and it answers
//! nothing while its interface is disabled. The mouse takes the byte after each 0xD4 while the
//! auxiliary interface is enabled, and answers as a PS/2 mouse does: 0xFA, the reset's 0xAA and
//! ID, Get ID's ID (0x03 once a wheel mouse was knocked with the sample rates 200, 100, 80), and,
//! reporting, its packets (3 bytes, 4 with the wheel ID). Every write is logged.

use std::collections::VecDeque;
use std::vec::Vec;

use super::controller::*;
use super::keyboard::SET_LIGHTS;
use super::mouse::{ENABLE_REPORTING, GET_ID, KNOCK, SET_RESOLUTION, SET_SAMPLE_RATE, WHEEL_ID};
use crate::hal::Io;

/// The keyboard behind the simulated controller.
pub struct SimKeyboard {
    /// The lights its last lights command set.
    pub lights: u8,
    /// How many of the next bytes it is sent it asks for again.
    pub resends: u8,
    /// Its self-test's answer to a reset.
    pub self_test: u8,
    /// The bytes it took, in order.
    pub taken: Vec<u8>,
    awaiting_lights: bool,
}

impl SimKeyboard {
    pub fn new() -> Self {
        SimKeyboard {
            lights: 0xFF,
            resends: 0,
            self_test: SELF_TEST_PASSED,
            taken: Vec::new(),
            awaiting_lights: false,
        }
    }
}

/// The mouse behind the simulated controller's auxiliary port.
pub struct SimMouse {
    /// Whether it answers the IntelliMouse knock.
    pub wheel: bool,
    /// Its ID: 0x00, or 0x03 once knocked.
    pub id: u8,
    /// How many of the next bytes it is sent it asks for again.
    pub resends: u8,
    /// Its self-test's answer to a reset.
    pub self_test: u8,
    /// The bytes it took, in order (resent ones once).
    pub taken: Vec<u8>,
    pub reporting: bool,
    pub resolution: u8,
    pub sample_rate: u8,
    /// The sample rates set since the reset, in order.
    rates: Vec<u8>,
    /// The command whose argument comes next.
    awaiting: Option<u8>,
}

impl SimMouse {
    pub fn new(wheel: bool) -> Self {
        SimMouse {
            wheel,
            id: 0,
            resends: 0,
            self_test: SELF_TEST_PASSED,
            taken: Vec::new(),
            reporting: false,
            resolution: 0x02,
            sample_rate: 100,
            rates: Vec::new(),
            awaiting: None,
        }
    }

    /// The bytes it answers `byte` with.
    fn takes(&mut self, byte: u8) -> Vec<u8> {
        if self.resends > 0 {
            self.resends -= 1;
            return [RESEND].into();
        }
        self.taken.push(byte);
        if let Some(command) = self.awaiting.take() {
            match command {
                SET_SAMPLE_RATE => {
                    self.sample_rate = byte;
                    self.rates.push(byte);
                    if self.wheel && self.rates.ends_with(&KNOCK) {
                        self.id = WHEEL_ID;
                    }
                }
                _ => self.resolution = byte,
            }
            return [ACK].into();
        }
        match byte {
            RESET => {
                (self.id, self.reporting) = (0, false);
                self.rates.clear();
                [ACK, self.self_test, 0x00].into()
            }
            GET_ID => [ACK, self.id].into(),
            SET_SAMPLE_RATE | SET_RESOLUTION => {
                self.awaiting = Some(byte);
                [ACK].into()
            }
            ENABLE_REPORTING => {
                self.reporting = true;
                [ACK].into()
            }
            _ => [ACK].into(),
        }
    }
}

pub struct SimController {
    pub present: bool,
    pub configuration: u8,
    pub keyboard: Option<SimKeyboard>,
    /// The mouse on the auxiliary port: none for no mouse (or no port).
    pub mouse: Option<SimMouse>,
    /// The bytes waiting at the data port, each marked as the mouse's or not.
    pub output: VecDeque<(u8, bool)>,
    /// Every write: (port, byte).
    pub writes: Vec<(u16, u8)>,
    /// A key byte that arrives just before the mouse's next answer (a keystroke during the
    /// mouse's set-up).
    pub keystroke_during_aux: Option<u8>,
    interface_enabled: bool,
    aux_enabled: bool,
    awaiting_configuration: bool,
    awaiting_aux: bool,
    last: u8,
}

impl SimController {
    /// A controller as firmware leaves it (translating, the mouse's interrupt on, the keyboard's
    /// off), a keyboard and a wheel mouse behind it.
    pub fn new() -> Self {
        SimController {
            present: true,
            configuration: TRANSLATION | MOUSE_INTERRUPT | 0x04,
            keyboard: Some(SimKeyboard::new()),
            mouse: Some(SimMouse::new(true)),
            output: VecDeque::new(),
            writes: Vec::new(),
            keystroke_during_aux: None,
            interface_enabled: true,
            aux_enabled: true,
            awaiting_configuration: false,
            awaiting_aux: false,
            last: 0,
        }
    }

    /// The keyboard sends `bytes` (keys pressed and released).
    pub fn type_bytes(&mut self, bytes: &[u8]) {
        self.output.extend(bytes.iter().map(|&b| (b, false)));
    }

    /// The mouse, reporting, moves by (`dx`, `dy`) (y growing upward), its buttons `buttons`
    /// (byte 0's bits), its wheel by `dz`: the packet it sends.
    pub fn move_mouse(&mut self, dx: i16, dy: i16, buttons: u8, dz: i8) {
        let Some(mouse) = self.mouse.as_ref().filter(|m| m.reporting) else {
            return;
        };
        let first = 0x08 | buttons & 0x07 | u8::from(dx < 0) << 4 | u8::from(dy < 0) << 5;
        let mut packet = Vec::from([first, dx as u8, dy as u8]);
        if mouse.id == WHEEL_ID {
            packet.push(dz as u8);
        }
        self.output.extend(packet.into_iter().map(|b| (b, true)));
    }

    /// The controller commands written, in order.
    pub fn commands(&self) -> Vec<u8> {
        self.writes
            .iter()
            .filter(|&&(port, _)| port == COMMAND)
            .map(|&(_, byte)| byte)
            .collect()
    }

    fn keyboard_takes(&mut self, byte: u8) {
        if !self.interface_enabled {
            return;
        }
        let Some(keyboard) = self.keyboard.as_mut() else {
            return;
        };
        if keyboard.resends > 0 {
            keyboard.resends -= 1;
            self.output.push_back((RESEND, false));
            return;
        }
        keyboard.taken.push(byte);
        self.output.push_back((ACK, false));
        if keyboard.awaiting_lights {
            keyboard.awaiting_lights = false;
            keyboard.lights = byte;
            return;
        }
        match byte {
            RESET => {
                let answer = keyboard.self_test;
                self.output.push_back((answer, false));
            }
            SET_LIGHTS => keyboard.awaiting_lights = true,
            _ => {}
        }
    }

    fn mouse_takes(&mut self, byte: u8) {
        if !self.aux_enabled {
            return;
        }
        let Some(mouse) = self.mouse.as_mut() else {
            return;
        };
        let answer = mouse.takes(byte);
        if let Some(key) = self.keystroke_during_aux.take() {
            self.output.push_back((key, false));
        }
        self.output.extend(answer.into_iter().map(|b| (b, true)));
    }
}

impl Io for SimController {
    fn out(&mut self, port: u16, byte: u8) {
        self.writes.push((port, byte));
        if !self.present {
            return;
        }
        match (port, byte) {
            (COMMAND, READ_CONFIGURATION) => self.output.push_back((self.configuration, false)),
            (COMMAND, WRITE_CONFIGURATION) => self.awaiting_configuration = true,
            (COMMAND, WRITE_AUX) => self.awaiting_aux = true,
            (COMMAND, DISABLE_KEYBOARD) => {
                self.interface_enabled = false;
                self.configuration |= KEYBOARD_DISABLED;
            }
            (COMMAND, ENABLE_KEYBOARD) => {
                self.interface_enabled = true;
                self.configuration &= !KEYBOARD_DISABLED;
            }
            (COMMAND, DISABLE_AUX) => {
                self.aux_enabled = false;
                self.configuration |= AUX_DISABLED;
            }
            (COMMAND, ENABLE_AUX) => {
                self.aux_enabled = true;
                self.configuration &= !AUX_DISABLED;
            }
            (DATA, _) if self.awaiting_configuration => {
                self.awaiting_configuration = false;
                self.configuration = byte;
                self.interface_enabled = byte & KEYBOARD_DISABLED == 0;
                self.aux_enabled = byte & AUX_DISABLED == 0;
            }
            (DATA, _) if self.awaiting_aux => {
                self.awaiting_aux = false;
                self.mouse_takes(byte);
            }
            (DATA, _) => self.keyboard_takes(byte),
            _ => {}
        }
    }

    fn read(&mut self, port: u16) -> u8 {
        if !self.present {
            return 0xFF;
        }
        match port {
            STATUS => match self.output.front() {
                None => 0,
                Some(&(_, false)) => OUTPUT_FULL,
                Some(&(_, true)) => OUTPUT_FULL | AUX_OUTPUT_FULL,
            },
            DATA => {
                if let Some((byte, _)) = self.output.pop_front() {
                    self.last = byte;
                }
                self.last
            }
            _ => 0xFF,
        }
    }

    fn read_word(&mut self, _port: u16) -> u16 {
        unimplemented!("the controller has no word ports")
    }
}
