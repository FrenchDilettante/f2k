//! The i8042 controller itself: its ports, its status and configuration bits, its own commands,
//! the polled byte exchange bring-up runs on, and bring-up's controller part.
//!
//! The controller's registers: data at port 0x60, status at port 0x64 (read), its own commands to
//! port 0x64 (write). A byte written to the data port goes to the keyboard, or to the mouse on the
//! auxiliary port when the controller command 0xD4 came just before it; each device acknowledges a
//! command with 0xFA (0xFE asks for it again). A byte waiting at the data port is the mouse's when
//! the status's bit 5 is set, the keyboard's (or the controller's own reply) otherwise: each
//! port's service routine takes only its own device's bytes ([`service`]), and bring-up's polled
//! exchange with one device passes over the other's.
//!
//! Bring-up ([`Controller::bring_up`], run once at boot, polled, before either interrupt is
//! connected), as Windows 2000's i8042prt initializes the hardware: both interfaces disabled
//! (0xAD, 0xA7) and stale bytes drained, the configuration byte read; the auxiliary interface
//! enabled (0xA8) and the mouse reset and set up ([`super::mouse`]); the keyboard interface
//! enabled and the keyboard reset ([`super::keyboard`]); the mouse's reporting enabled (0xF4);
//! then the configuration written back: the keyboard's interrupt on, the mouse's interrupt on and
//! its clock running when a mouse answered (off and stopped otherwise), translation as found. A
//! missing or silent device is a normal outcome, not a failure. Under the kernel option
//! [`NO_MOUSE`](super::mouse::NO_MOUSE) bring-up leaves the auxiliary port alone, as with no
//! mouse plugged in.

use super::keyboard::{Exchange, Keyboard};
use super::mouse::Mouse;
use crate::hal::Io;

/// The controller's data port: the waiting byte (read), a device's bytes (write).
pub const DATA: u16 = 0x60;
/// The controller's status (read) and command (write) port.
pub const STATUS: u16 = 0x64;
pub const COMMAND: u16 = 0x64;

/// Status: a byte waits at the data port (reading it clears the bit).
pub const OUTPUT_FULL: u8 = 1 << 0;
/// Status: the controller has not taken the last byte written yet.
pub const INPUT_FULL: u8 = 1 << 1;
/// Status: the waiting byte is the mouse's (i8042prt's MOUSE_OUTPUT_BUFFER_FULL).
pub const AUX_OUTPUT_FULL: u8 = 1 << 5;

/// Controller commands: read the configuration byte (its reply at the data port), write it (the
/// byte next written to the data port), disable and enable the auxiliary (mouse) interface,
/// disable and enable the keyboard interface, and send the next data byte to the mouse.
pub const READ_CONFIGURATION: u8 = 0x20;
pub const WRITE_CONFIGURATION: u8 = 0x60;
pub const DISABLE_AUX: u8 = 0xA7;
pub const ENABLE_AUX: u8 = 0xA8;
pub const DISABLE_KEYBOARD: u8 = 0xAD;
pub const ENABLE_KEYBOARD: u8 = 0xAE;
pub const WRITE_AUX: u8 = 0xD4;
/// Controller command: pulse the output port's bit 0, the processor's reset line (the machine
/// restarts, the PC/AT's way).
pub const PULSE_RESET: u8 = 0xFE;

/// The configuration byte: the keyboard interrupt (IRQ 1), the mouse interrupt (IRQ 12), the
/// keyboard's and the mouse's clocks stopped (their interfaces disabled), scan-code translation
/// (left as found: on).
pub const KEYBOARD_INTERRUPT: u8 = 1 << 0;
pub const MOUSE_INTERRUPT: u8 = 1 << 1;
pub const KEYBOARD_DISABLED: u8 = 1 << 4;
pub const AUX_DISABLED: u8 = 1 << 5;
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
/// How many times a byte a device asks for again is sent before the exchange is abandoned.
pub(super) const RESENDS: u8 = 3;

/// The controller's two device ports.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Port {
    Keyboard,
    /// The auxiliary port: the mouse.
    Aux,
}

impl Port {
    /// Whose byte waits, by the status `status` (a byte waiting).
    fn of(status: u8) -> Port {
        if status & AUX_OUTPUT_FULL != 0 {
            Port::Aux
        } else {
            Port::Keyboard
        }
    }
}

/// A service routine's body: the waiting byte, if the controller has one and it is `port`'s
/// device's (a stale interrupt finds none; the other device's byte is left for its own routine,
/// as i8042prt's routines leave it).
pub fn service<IoT: Io>(io: &mut IoT, port: Port) -> Option<u8> {
    let status = io.read(STATUS);
    (status & OUTPUT_FULL != 0 && Port::of(status) == port).then(|| io.read(DATA))
}

/// The waiting byte, whoever's it is.
fn any_waiting<IoT: Io>(io: &mut IoT) -> Option<u8> {
    (io.read(STATUS) & OUTPUT_FULL != 0).then(|| io.read(DATA))
}

/// What bring-up found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BringUp {
    /// The configuration byte as found.
    pub configuration: u8,
    pub keyboard: Keyboard,
    pub mouse: Mouse,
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
    /// Bring-up leaves the auxiliary port unused ([`Controller::leave_aux_unused`]).
    aux_unused: bool,
}

impl<IoT: Io> Controller<IoT> {
    pub const fn new(io: IoT) -> Self {
        Controller {
            io,
            exchange: Exchange::Idle,
            dropped: 0,
            aux_unused: false,
        }
    }

    /// Bring-up is to leave the auxiliary port unused: no mouse reset, its interrupt off and its
    /// clock stopped, as with no mouse plugged in ([`Mouse::Unused`]).
    pub fn leave_aux_unused(&mut self) {
        self.aux_unused = true;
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

    /// The next byte from `port`'s device (the controller's own replies come as the keyboard's),
    /// polled until `expired` says the wait is over (it is asked with each empty poll's number, 0
    /// the wait's first). The other device's bytes met meanwhile are passed over: bring-up's.
    pub(super) fn poll(&mut self, port: Port, expired: &mut impl FnMut(u32) -> bool) -> Option<u8> {
        let mut attempt = 0u32;
        loop {
            let status = self.io.read(STATUS);
            if status & OUTPUT_FULL != 0 {
                let byte = self.io.read(DATA);
                if Port::of(status) == port {
                    return Some(byte);
                }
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
            if any_waiting(&mut self.io).is_none() {
                break;
            }
        }
    }

    /// Send `port`'s device a command byte by polling (the mouse's behind 0xD4): its
    /// acknowledgment awaited, a resend request honoured. False when the device never
    /// acknowledged it.
    pub(super) fn polled_send(
        &mut self,
        port: Port,
        byte: u8,
        expired: &mut impl FnMut(u32) -> bool,
    ) -> bool {
        for _ in 0..=RESENDS {
            if port == Port::Aux && !self.command(WRITE_AUX) {
                return false;
            }
            if !self.write(byte) {
                return false;
            }
            match self.poll(port, expired) {
                Some(ACK) => return true,
                Some(RESEND) => continue,
                _ => return false,
            }
        }
        false
    }

    /// Bring the controller, the keyboard and the mouse up, polled (see the module's
    /// description); `expired` bounds each wait for a device's answer. `toggles` is the console
    /// producer's boot state, shown on the lights.
    pub fn bring_up(
        &mut self,
        toggles: u8,
        expired: &mut impl FnMut(u32) -> bool,
    ) -> Result<BringUp, NoController> {
        if !(self.command(DISABLE_KEYBOARD) && self.command(DISABLE_AUX)) {
            return Err(NoController);
        }
        self.drain();
        if !self.command(READ_CONFIGURATION) {
            return Err(NoController);
        }
        let configuration = self.poll(Port::Keyboard, expired).ok_or(NoController)?;
        let mouse = if self.aux_unused {
            Mouse::Unused
        } else {
            self.reset_mouse(expired)
        };
        if !self.command(ENABLE_KEYBOARD) {
            return Err(NoController);
        }
        let keyboard = self.reset_keyboard(toggles, expired);
        self.drain();
        let mouse = self.enable_mouse(mouse, expired);
        let interrupts = if mouse.is_ready() {
            KEYBOARD_INTERRUPT | MOUSE_INTERRUPT
        } else {
            KEYBOARD_INTERRUPT | AUX_DISABLED
        };
        let written =
            configuration & !(KEYBOARD_DISABLED | AUX_DISABLED | MOUSE_INTERRUPT) | interrupts;
        if !(self.command(WRITE_CONFIGURATION) && self.write(written)) {
            return Err(NoController);
        }
        self.exchange = Exchange::Idle;
        Ok(BringUp {
            configuration,
            keyboard,
            mouse,
        })
    }
}

#[cfg(target_arch = "x86")]
mod target {
    use super::*;
    use crate::hal::Ports;

    /// How long bring-up waits for each of a device's answers: 50 ticks, about half a second (a
    /// real keyboard's or mouse's self-test takes a few hundred milliseconds).
    const ANSWER_TICKS: u64 = 50;

    /// Bring the controller and its devices up and connect their interrupts; reports the outcome
    /// on COM1. Runs after the interrupt core (bring-up's waits read the tick), before the first
    /// user process.
    pub fn init() {
        let mut until = 0;
        let mut expired = |attempt: u32| {
            let now = crate::interrupt::clock::ticks();
            if attempt == 0 {
                until = now + ANSWER_TICKS;
            }
            now >= until
        };
        // Bring-up polls on a controller of its own, at the boot's level rather than the
        // extensions': its waits read the tick, and the deferred work the tick queues meanwhile
        // runs as it always has.
        let mut controller = Controller::new(Ports);
        if crate::boot::cmdline::kernel_option(
            crate::boot::cmdline::kernel_command_line(),
            super::super::mouse::NO_MOUSE,
        ) {
            controller.leave_aux_unused();
        }
        let Ok(found) = controller.bring_up(rtl::console::input::BOOT_TOGGLES, &mut expired) else {
            crate::klog!(Screen, "kbd", "kbd: no i8042 controller answered");
            return;
        };
        super::super::keyboard::start(controller, &found);
        super::super::mouse::start(found.mouse);
    }
}

#[cfg(target_arch = "x86")]
pub use target::init;

#[cfg(test)]
mod tests {
    use super::super::keyboard::SET_LIGHTS;
    use super::super::mouse::Mouse;
    use super::super::sim::SimController;
    use super::*;

    /// A wait that gives up after a few empty polls.
    fn bounded(attempt: u32) -> bool {
        attempt >= 8
    }

    fn fresh() -> Controller<SimController> {
        Controller::new(SimController::new())
    }

    /// Bring-up with no mouse: both interfaces disabled, stale bytes drained, the configuration
    /// read, the auxiliary interface tried (nothing answers the mouse's reset), the keyboard
    /// interface enabled and the keyboard reset and its lights set — the boot's toggles; then the
    /// configuration written back with the keyboard's interrupt on and its clock running, the
    /// mouse's interrupt off and its clock stopped, translation as found.
    #[test]
    fn bring_up_resets_the_keyboard_and_enables_its_interrupt() {
        let mut controller = fresh();
        controller.io().mouse = None;
        controller.io().type_bytes(&[0x1E, 0x9E]);
        let found = controller.bring_up(0, &mut bounded).unwrap();
        assert_eq!(
            found,
            BringUp {
                configuration: TRANSLATION
                    | MOUSE_INTERRUPT
                    | 0x04
                    | KEYBOARD_DISABLED
                    | AUX_DISABLED,
                keyboard: Keyboard::Ready,
                mouse: Mouse::Absent,
            }
        );
        assert!(found.translation());
        let sim = controller.io();
        assert_eq!(
            sim.commands(),
            [
                DISABLE_KEYBOARD,
                DISABLE_AUX,
                READ_CONFIGURATION,
                ENABLE_AUX,
                WRITE_AUX,
                ENABLE_KEYBOARD,
                WRITE_CONFIGURATION,
            ]
        );
        assert_eq!(
            sim.configuration,
            TRANSLATION | KEYBOARD_INTERRUPT | AUX_DISABLED | 0x04,
            "the keyboard's interrupt on, the mouse's off, the rest as found"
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

    /// The service routine reads the waiting byte when it is its port's, and nothing when none
    /// waits or the other port's does.
    #[test]
    fn the_service_routine_reads_the_waiting_byte() {
        let mut sim = SimController::new();
        assert_eq!(service(&mut sim, Port::Keyboard), None);
        sim.type_bytes(&[0x1E]);
        assert_eq!(service(&mut sim, Port::Aux), None, "the keyboard's byte");
        assert_eq!(service(&mut sim, Port::Keyboard), Some(0x1E));
        assert_eq!(service(&mut sim, Port::Keyboard), None);
    }
}
