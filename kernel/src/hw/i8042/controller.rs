//! The i8042 controller itself: its ports, its status and configuration bits, its own commands,
//! the polled byte exchange bring-up runs on, and bring-up's controller part.
//!
//! The controller's registers: data at port 0x60, status at port 0x64 (read), its own commands to
//! port 0x64 (write). Bytes written to the data port once the keyboard interface is enabled go to
//! the keyboard, which acknowledges each command with 0xFA (0xFE asks for it again).

use super::keyboard::{Exchange, Keyboard};
use crate::hal::Io;

/// The controller's data port: the waiting byte (read), the keyboard's bytes (write).
pub const DATA: u16 = 0x60;
/// The controller's status (read) and command (write) port.
pub const STATUS: u16 = 0x64;
pub const COMMAND: u16 = 0x64;

/// Status: a byte waits at the data port (reading it clears the bit).
pub const OUTPUT_FULL: u8 = 1 << 0;
/// Status: the controller has not taken the last byte written yet.
pub const INPUT_FULL: u8 = 1 << 1;

/// Controller commands: read the configuration byte (its reply at the data port), write it (the
/// byte next written to the data port), disable and enable the keyboard interface.
pub const READ_CONFIGURATION: u8 = 0x20;
pub const WRITE_CONFIGURATION: u8 = 0x60;
pub const DISABLE_KEYBOARD: u8 = 0xAD;
pub const ENABLE_KEYBOARD: u8 = 0xAE;
/// Controller command: pulse the output port's bit 0, the processor's reset line (the machine
/// restarts, the PC/AT's way).
pub const PULSE_RESET: u8 = 0xFE;

/// The configuration byte: the keyboard interrupt (IRQ 1), the mouse interrupt (left as found),
/// scan-code translation (left as found: on).
pub const KEYBOARD_INTERRUPT: u8 = 1 << 0;
#[cfg_attr(not(test), allow(dead_code))]
pub const MOUSE_INTERRUPT: u8 = 1 << 1;
pub const TRANSLATION: u8 = 1 << 6;

/// Device commands and replies the keyboard's and the mouse's share: reset; acknowledged, send the
/// last byte again, self-test passed.
pub const RESET: u8 = 0xFF;
pub const ACK: u8 = 0xFA;
pub const RESEND: u8 = 0xFE;
pub const SELF_TEST_PASSED: u8 = 0xAA;

/// How many status reads a wait for the controller to take a byte makes before giving up.
const INPUT_POLLS: u32 = 100_000;
/// How many stale bytes a drain reads at most.
const DRAIN_BYTES: usize = 32;
/// How many times a byte the keyboard asks for again is sent before the exchange is abandoned.
pub(super) const RESENDS: u8 = 3;

/// The service routine's body: the waiting byte, if the controller has one (a stale interrupt
/// finds none).
pub fn service<IoT: Io>(io: &mut IoT) -> Option<u8> {
    (io.read(STATUS) & OUTPUT_FULL != 0).then(|| io.read(DATA))
}

/// What bring-up found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BringUp {
    /// The configuration byte as found.
    pub configuration: u8,
    pub keyboard: Keyboard,
}

impl BringUp {
    /// Whether the controller translates the keyboard's scan codes.
    pub fn translation(&self) -> bool {
        self.configuration & TRANSLATION != 0
    }
}

/// The controller answered none of bring-up's commands: no i8042.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NoController;

/// The controller and the driver's command state.
pub struct Controller<IoT: Io> {
    io: IoT,
    /// The keyboard's lights exchange under way.
    pub(super) exchange: Exchange,
    /// Lights requests dropped because an exchange was under way.
    pub(super) dropped: u32,
}

impl<IoT: Io> Controller<IoT> {
    pub const fn new(io: IoT) -> Self {
        Controller {
            io,
            exchange: Exchange::Idle,
            dropped: 0,
        }
    }

    /// The port space (the host tests' simulation).
    #[cfg(test)]
    pub fn io(&mut self) -> &mut IoT {
        &mut self.io
    }

    /// Wait until the controller can take a byte; false if it never could.
    pub(super) fn ready(&mut self) -> bool {
        (0..INPUT_POLLS).any(|_| self.io.read(STATUS) & INPUT_FULL == 0)
    }

    /// A controller command.
    pub(super) fn command(&mut self, command: u8) -> bool {
        let ready = self.ready();
        if ready {
            self.io.out(COMMAND, command);
        }
        ready
    }

    /// Restart the machine through the controller's reset line: false when the controller never
    /// took the command (no controller, or one stuck busy), and the machine runs on.
    pub fn pulse_reset(&mut self) -> bool {
        self.command(PULSE_RESET)
    }

    /// A byte to the data port: the keyboard's, or a controller command's argument.
    pub(super) fn write(&mut self, byte: u8) -> bool {
        let ready = self.ready();
        if ready {
            self.io.out(DATA, byte);
        }
        ready
    }

    /// The next byte at the data port, polled until `expired` says the wait is over (it is asked
    /// with each empty poll's number, 0 the wait's first).
    pub(super) fn poll(&mut self, expired: &mut impl FnMut(u32) -> bool) -> Option<u8> {
        let mut attempt = 0u32;
        loop {
            if let Some(byte) = service(&mut self.io) {
                return Some(byte);
            }
            if expired(attempt) {
                return None;
            }
            attempt = attempt.wrapping_add(1);
        }
    }

    /// Read and discard what waits at the data port.
    pub(super) fn drain(&mut self) {
        for _ in 0..DRAIN_BYTES {
            if service(&mut self.io).is_none() {
                break;
            }
        }
    }

    /// Send a keyboard command byte by polling: its acknowledgment awaited, a resend request
    /// honoured. False when the keyboard never acknowledged it.
    pub(super) fn polled_send(&mut self, byte: u8, expired: &mut impl FnMut(u32) -> bool) -> bool {
        for _ in 0..=RESENDS {
            if !self.write(byte) {
                return false;
            }
            match self.poll(expired) {
                Some(ACK) => return true,
                Some(RESEND) => continue,
                _ => return false,
            }
        }
        false
    }

    /// Bring the controller and keyboard up, polled (see the module's description); `expired`
    /// bounds each wait for the keyboard's answer. `toggles` is the producer's boot state, shown on
    /// the lights.
    pub fn bring_up(
        &mut self,
        toggles: u8,
        expired: &mut impl FnMut(u32) -> bool,
    ) -> Result<BringUp, NoController> {
        if !self.command(DISABLE_KEYBOARD) {
            return Err(NoController);
        }
        self.drain();
        if !self.command(READ_CONFIGURATION) {
            return Err(NoController);
        }
        let configuration = self.poll(expired).ok_or(NoController)?;
        if !(self.command(WRITE_CONFIGURATION) && self.write(configuration | KEYBOARD_INTERRUPT)) {
            return Err(NoController);
        }
        if !self.command(ENABLE_KEYBOARD) {
            return Err(NoController);
        }
        let keyboard = self.reset_keyboard(toggles, expired);
        self.drain();
        self.exchange = Exchange::Idle;
        Ok(BringUp {
            configuration,
            keyboard,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::keyboard::SET_LIGHTS;
    use super::super::sim::SimController;
    use super::*;

    /// A wait that gives up after a few empty polls.
    fn bounded(attempt: u32) -> bool {
        attempt >= 8
    }

    fn fresh() -> Controller<SimController> {
        Controller::new(SimController::new())
    }

    /// Bring-up: the interface disabled, stale bytes drained, the configuration read and written
    /// back with the keyboard interrupt (translation and the mouse as found), the interface
    /// enabled, then the keyboard reset and its lights set — the boot's toggles.
    #[test]
    fn bring_up_resets_the_keyboard_and_enables_its_interrupt() {
        let mut controller = fresh();
        controller.io().type_bytes(&[0x1E, 0x9E]);
        let found = controller.bring_up(0, &mut bounded).unwrap();
        assert_eq!(
            found,
            BringUp {
                configuration: TRANSLATION | MOUSE_INTERRUPT | 0x04 | 1 << 4,
                keyboard: Keyboard::Ready,
            }
        );
        assert!(found.translation());
        let sim = controller.io();
        assert_eq!(
            sim.commands(),
            [
                DISABLE_KEYBOARD,
                READ_CONFIGURATION,
                WRITE_CONFIGURATION,
                ENABLE_KEYBOARD
            ]
        );
        assert_eq!(
            sim.configuration,
            TRANSLATION | MOUSE_INTERRUPT | 0x04 | KEYBOARD_INTERRUPT,
            "the interrupt on, the rest as found"
        );
        let keyboard = sim.keyboard.as_ref().unwrap();
        assert_eq!(keyboard.taken, [RESET, SET_LIGHTS, 0]);
        assert_eq!(keyboard.lights, 0);
        assert!(sim.output.is_empty(), "nothing left waiting");
        assert_eq!(controller.exchange(), Exchange::Idle);
    }

    /// A missing keyboard, one whose self-test fails, and a keyboard that asks for its reset again
    /// are normal outcomes; a missing controller is the only failure.
    #[test]
    fn bring_up_reports_what_it_found() {
        let mut controller = fresh();
        controller.io().keyboard = None;
        assert_eq!(
            controller.bring_up(0, &mut bounded).unwrap().keyboard,
            Keyboard::Silent
        );
        let mut controller = fresh();
        controller.io().keyboard.as_mut().unwrap().self_test = 0xFC;
        assert_eq!(
            controller.bring_up(0, &mut bounded).unwrap().keyboard,
            Keyboard::Failed(0xFC)
        );
        let mut controller = fresh();
        controller.io().keyboard.as_mut().unwrap().resends = 2;
        assert_eq!(
            controller.bring_up(0, &mut bounded).unwrap().keyboard,
            Keyboard::Ready
        );
        assert_eq!(
            controller.io().keyboard.as_ref().unwrap().taken,
            [RESET, SET_LIGHTS, 0]
        );
        let mut controller = fresh();
        controller.io().present = false;
        assert_eq!(controller.bring_up(0, &mut bounded), Err(NoController));
    }

    /// The machine's reset: 0xFE to the controller's command port, once it takes a byte; a missing
    /// controller (every status bit set, the input buffer never empty) is sent nothing, and says
    /// so.
    #[test]
    fn the_reset_pulses_the_controllers_reset_line() {
        let mut controller = fresh();
        assert!(controller.pulse_reset());
        assert_eq!(controller.io().commands(), [PULSE_RESET]);
        assert_eq!(controller.io().writes, [(COMMAND, 0xFE)]);
        let mut absent = fresh();
        absent.io().present = false;
        assert!(!absent.pulse_reset());
        assert!(absent.io().writes.is_empty());
    }

    /// The service routine reads the waiting byte, and nothing when none waits.
    #[test]
    fn the_service_routine_reads_the_waiting_byte() {
        let mut sim = SimController::new();
        assert_eq!(service(&mut sim), None);
        sim.type_bytes(&[0x1E]);
        assert_eq!(service(&mut sim), Some(0x1E));
        assert_eq!(service(&mut sim), None);
    }
}
