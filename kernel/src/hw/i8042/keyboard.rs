//! The PS/2 keyboard behind the i8042 keyboard controller: IRQ 1, and the bytes the console's
//! key-event producer decodes.
//!
//! The keyboard acknowledges each command with 0xFA (0xFE asks for it again). The controller is
//! left translating (configuration bit 6): what the keyboard sends reaches the data port as the
//! original PC/XT-compatible scan codes, which is what the producer (`rtl::console::input`)
//! decodes. The keyboard's own typematic repeats are taken as they come.
//!
//! The interrupt object claims vector 0x31 at the [`KEYBOARD`] level. Its service routine reads the
//! one waiting byte (the read is what ends IRQ 1), puts it in a byte ring, and defers the rest to a
//! DPC: several bytes can arrive before the DPC runs, so the ring holds them in order, a byte that
//! finds it full lost and counted. The DPC takes them out in order. The keyboard's replies to the
//! driver's own commands come back through the same interrupt, between key bytes, so the driver's
//! command state machine ([`Controller::receive`]) claims those first; every other byte is key
//! data. While a GUI program is in the foreground (`win32k::input::takes_keyboard`) it goes to
//! win32k's raw input thread (`win32k::input::raw_byte`), which makes it a window's key message;
//! otherwise it is fed to the console's producer (`csr::key_byte`), which appends the records it
//! completes to the console's input buffer and asks for the lights a toggle key's make changes.
//! The lights are the one command the driver sends after bring-up: 0xED, then its argument, each
//! acknowledged; a request that arrives while an exchange is under way is dropped (the lights
//! converge on the next toggle). win32k's toggles are shown the same way ([`show_toggles`]): its
//! key state and the console's producer keep theirs apart. The service routine reaches only the
//! ports and the ring; the rest of the driver's state (the command state, the losses already
//! reported) is its device extension's, which the DPC owns at the dispatch level, the console's own
//! level too.
//!
//! Bring-up ([`Controller::bring_up`], run once at boot, polled, before the interrupt is
//! connected): the keyboard interface disabled and stale bytes drained, the configuration byte
//! read and written back with the keyboard interrupt enabled (translation and the mouse's bits as
//! found), the interface enabled, the keyboard reset (0xFF: 0xFA, then 0xAA once its self-test
//! passes) and its lights set to the producer's boot toggles. A missing or silent keyboard is a
//! normal outcome, not a failure.
//!
//! [`KEYBOARD`]: crate::interrupt::irql::KEYBOARD

use super::controller::{Controller, ACK, RESEND, RESENDS, RESET, SELF_TEST_PASSED};
use crate::hal::Io;

/// Keyboard commands: set the lights (one argument byte follows).
pub const SET_LIGHTS: u8 = 0xED;

/// The lights argument's bits.
pub const SCROLL_LOCK_LIGHT: u8 = 1 << 0;
pub const NUM_LOCK_LIGHT: u8 = 1 << 1;
pub const CAPS_LOCK_LIGHT: u8 = 1 << 2;

/// The keyboard's ISA line.
pub const LINE: u8 = 1;

/// IRQ 1's vector on the standard PC (the ACPI PC hands the line its own at connect).
pub const VECTOR: u8 = crate::hal::interrupt_vector(LINE);

/// The lights argument showing the producer's toggles.
pub fn lights(toggles: u8) -> u8 {
    use rtl::console::layout::{CAPS_LOCK, NUM_LOCK, SCROLL_LOCK};
    [
        (CAPS_LOCK, CAPS_LOCK_LIGHT),
        (NUM_LOCK, NUM_LOCK_LIGHT),
        (SCROLL_LOCK, SCROLL_LOCK_LIGHT),
    ]
    .iter()
    .filter(|&&(toggle, _)| toggles & toggle != 0)
    .fold(0, |argument, &(_, light)| argument | light)
}
/// The lights exchange, as far as it has gone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Exchange {
    Idle,
    /// 0xED sent, its acknowledgment awaited.
    Command {
        argument: u8,
        resends: u8,
    },
    /// The argument sent, its acknowledgment awaited.
    Argument {
        argument: u8,
        resends: u8,
    },
}

/// What a byte from the keyboard was.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Received {
    /// The keyboard's reply to the driver's own command, consumed.
    Reply,
    /// Key data, for the producer.
    Key(u8),
}

/// How bring-up found the keyboard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Keyboard {
    /// Reset, its self-test passed, its lights set.
    Ready,
    /// Nothing answered the reset.
    Silent,
    /// The reset answered with something else: the byte it sent.
    Failed(u8),
}

impl<IoT: Io> Controller<IoT> {
    /// The lights exchange's state.
    #[cfg(test)]
    pub fn exchange(&self) -> Exchange {
        self.exchange
    }

    /// Lights requests dropped mid-exchange so far.
    #[cfg(test)]
    pub fn dropped(&self) -> u32 {
        self.dropped
    }

    /// Bring-up's keyboard part, polled: reset it (0xFF: 0xFA, then 0xAA once its self-test
    /// passes) and set its lights to `toggles`.
    pub(super) fn reset_keyboard(
        &mut self,
        toggles: u8,
        expired: &mut impl FnMut(u32) -> bool,
    ) -> Keyboard {
        if !self.polled_send(RESET, expired) {
            return Keyboard::Silent;
        }
        match self.poll(expired) {
            Some(SELF_TEST_PASSED) => {
                if self.polled_send(SET_LIGHTS, expired) {
                    self.polled_send(lights(toggles), expired);
                }
                Keyboard::Ready
            }
            Some(other) => Keyboard::Failed(other),
            None => Keyboard::Silent,
        }
    }

    /// Show `toggles` on the lights: the exchange starts with 0xED, unless one is under way, when
    /// the request is dropped. False when nothing was sent.
    pub fn set_lights(&mut self, toggles: u8) -> bool {
        if self.exchange != Exchange::Idle {
            self.dropped += 1;
            return false;
        }
        let argument = lights(toggles);
        let sent = self.write(SET_LIGHTS);
        if sent {
            self.exchange = Exchange::Command {
                argument,
                resends: 0,
            };
        }
        sent
    }

    /// Show the toggles `request` asks for, if it asks (see [`Controller::set_lights`]).
    pub fn show(&mut self, request: LightsRequest) {
        if let Some(toggles) = request.0 {
            self.set_lights(toggles);
        }
    }

    /// Classify a byte from the keyboard: the reply the exchange under way awaits is consumed (and
    /// the exchange moves on); anything else is key data.
    pub fn receive(&mut self, byte: u8) -> Received {
        let (next, resend) = match (self.exchange, byte) {
            (Exchange::Command { argument, .. }, ACK) => {
                self.write(argument);
                (
                    Exchange::Argument {
                        argument,
                        resends: 0,
                    },
                    None,
                )
            }
            (Exchange::Argument { .. }, ACK) => (Exchange::Idle, None),
            (Exchange::Command { argument, resends }, RESEND) => (
                Exchange::Command {
                    argument,
                    resends: resends + 1,
                },
                Some((SET_LIGHTS, resends)),
            ),
            (Exchange::Argument { argument, resends }, RESEND) => (
                Exchange::Argument {
                    argument,
                    resends: resends + 1,
                },
                Some((argument, resends)),
            ),
            _ => return Received::Key(byte),
        };
        self.exchange = next;
        if let Some((again, resends)) = resend {
            // A keyboard that keeps asking has the exchange abandoned: the next toggle tries anew.
            if resends >= RESENDS || !self.write(again) {
                self.exchange = Exchange::Idle;
            }
        }
        Received::Reply
    }
}

/// The lights a key byte asks for, as the producer reaches them: kept while the producer runs,
/// then shown through the driver ([`Controller::show`]) once the console is no longer borrowed (the
/// console and the driver's command state are both the dispatch level's, reached one at a time).
/// A byte completes at most one key, so it asks at most once.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LightsRequest(Option<u8>);

impl rtl::console::input::Lights for LightsRequest {
    fn set(&mut self, toggles: u8) {
        self.0 = Some(toggles);
    }
}

#[cfg(target_arch = "x86")]
mod target {
    use super::super::controller::service as read_waiting;
    use super::super::ring::{ByteRing, DrainInterlock};
    use super::*;
    use crate::hal::Ports;
    use crate::interrupt::dpc::{self, Dpc};
    use crate::interrupt::InterruptObject;
    use crate::level::{self, At, Dispatch, Keyboard as KeyboardLevel, LevelCell};

    /// How long bring-up waits for each of the keyboard's answers: 50 ticks, about half a second
    /// (a real keyboard's self-test takes a few hundred milliseconds).
    const ANSWER_TICKS: u64 = 50;

    /// The bytes the service routine reads, for the DPC: the one thing the two share.
    static RING: ByteRing = ByteRing::new();

    /// The keyboard's device extension, as Windows 2000's port driver keeps one: the driver's state
    /// past the service routine, which reaches only the ports and the ring. Once bring-up is over
    /// only the DPC touches it, so it is the dispatch level's.
    struct KbdExtension {
        /// The controller and the lights exchange under way.
        controller: Controller<Ports>,
        /// The ring's lost count the DPC last reported.
        reported_lost: u32,
    }

    static EXTENSION: LevelCell<Dispatch, KbdExtension> = LevelCell::new(KbdExtension {
        controller: Controller::new(Ports),
        reported_lost: 0,
    });
    /// The keyboard's interrupt: IRQ 1, served at the keyboard's level.
    static OBJECT: InterruptObject = InterruptObject::at_keyboard(service, 0, VECTOR, false, false);
    static DPC: Dpc = Dpc::new(input_routine, 0);
    /// The DPC's drain, one processor at a time.
    static DRAIN: DrainInterlock = DrainInterlock::new();

    /// The service routine: runs claimed at the keyboard level. The one byte read ends the
    /// interrupt; everything else is the DPC's.
    fn service(keyboard: &mut At<KeyboardLevel>, _context: usize) -> bool {
        if let Some(byte) = read_waiting(&mut Ports) {
            RING.push(byte);
            dpc::enqueue_at(keyboard, &DPC, 0, 0);
        }
        true
    }

    /// The DPC: the ring's bytes in order, the keyboard's replies to the driver claimed, the rest
    /// fed to the console's producer.
    fn input_routine(dispatch: &mut At<Dispatch>, _: &Dpc, _context: usize, _: usize, _: usize) {
        DRAIN.run(|| drain_ring(dispatch));
    }

    /// The DPC's drain: the ring's bytes in order, then the losses.
    fn drain_ring(dispatch: &mut At<Dispatch>) {
        while let Some(byte) = RING.pop() {
            let received = EXTENSION.get(dispatch).controller.receive(byte);
            #[cfg(feature = "kbd-smoke")]
            crate::klog!(
                Debug,
                "kbd",
                "kbd: byte {:#04x}{}",
                byte,
                if received == Received::Reply {
                    " (reply)"
                } else {
                    ""
                }
            );
            if let Received::Key(byte) = received {
                if crate::win32k::input::takes_keyboard() {
                    crate::win32k::input::raw_byte(dispatch, byte);
                } else {
                    let mut lights = LightsRequest::default();
                    crate::csr::key_byte(dispatch, byte, &mut lights);
                    EXTENSION.get(dispatch).controller.show(lights);
                }
            }
        }
        let lost = RING.lost();
        let reported = &mut EXTENSION.get(dispatch).reported_lost;
        if lost != *reported {
            crate::klog!(
                Debug,
                "kbd",
                "kbd: {} byte(s) lost to a full ring",
                lost.wrapping_sub(*reported)
            );
            *reported = lost;
        }
    }

    /// Bring the keyboard up and connect its interrupt; reports the outcome on COM1. Runs after
    /// the interrupt core (bring-up's waits read the tick), before the first user process.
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
        // extension's: its waits read the tick, and the deferred work the tick queues meanwhile
        // runs as it always has.
        let mut controller = Controller::new(Ports);
        let Ok(found) = controller.bring_up(rtl::console::input::BOOT_TOGGLES, &mut expired) else {
            crate::klog!(Screen, "kbd", "kbd: no i8042 controller answered");
            return;
        };
        // The controller, brought up, is the DPC's from here.
        level::raised::<Dispatch, _>(|dispatch| EXTENSION.get(dispatch).controller = controller);
        assert!(
            crate::interrupt::connect_line(&OBJECT, LINE),
            "connecting the keyboard interrupt failed"
        );
        let translation = if found.translation() { "on" } else { "off" };
        match found.keyboard {
            Keyboard::Ready => {
                crate::klog!(
                    Debug,
                    "kbd",
                    sos,
                    "kbd: keyboard ready on IRQ 1 (translation {})",
                    translation
                );
            }
            Keyboard::Silent => {
                crate::klog!(
                    Screen,
                    "kbd",
                    "kbd: no keyboard answered the reset (IRQ 1 connected, translation {})",
                    translation
                );
            }
            Keyboard::Failed(byte) => {
                crate::klog!(
                    Screen,
                    "kbd",
                    "kbd: the keyboard's self-test answered {:#04x} (IRQ 1 connected, \
                     translation {})",
                    byte,
                    translation
                );
            }
        }
    }

    /// Show `toggles` (the layout's toggle bits) on the lights, for win32k's key state, whose
    /// toggles change outside the DPC (see [`Controller::set_lights`]).
    pub fn show_toggles(toggles: u8) {
        level::raised::<Dispatch, _>(|dispatch| {
            EXTENSION.get(dispatch).controller.set_lights(toggles);
        });
    }

    /// Restart the machine through the controller (the shutdown's reset): the driver's own
    /// controller, at its level, as every command it sends. False when the controller never took
    /// the command; the caller then restarts the machine another way.
    pub fn reset_machine() -> bool {
        level::raised::<Dispatch, _>(|dispatch| EXTENSION.get(dispatch).controller.pulse_reset())
    }
}

#[cfg(target_arch = "x86")]
pub use target::{init, reset_machine, show_toggles};

#[cfg(test)]
mod tests {
    use std::vec::Vec;

    use rtl::console::input::{KeyEventRecord, CAPSLOCK_ON};
    use rtl::console::layout::{CAPS_LOCK, NUM_LOCK, SCROLL_LOCK, VK_CAPITAL};
    use rtl::console::Console;

    use super::super::controller::{service, DATA};
    use super::super::sim::{SimController, SimKeyboard};
    use super::*;

    /// A wait that gives up after a few empty polls.
    fn bounded(attempt: u32) -> bool {
        attempt >= 8
    }

    fn fresh() -> Controller<SimController> {
        Controller::new(SimController::new())
    }

    /// The service routine's byte, the keyboard's replies claimed, the rest through the console's
    /// producer, until the controller has nothing waiting: the records the producer completed.
    fn pump(
        controller: &mut Controller<SimController>,
        console: &mut Console,
    ) -> Vec<KeyEventRecord> {
        let mut records = Vec::new();
        while let Some(byte) = service(controller.io()) {
            if let Received::Key(byte) = controller.receive(byte) {
                let mut lights = LightsRequest::default();
                console.key_byte(byte, &mut lights, &mut |_, record| records.push(record));
                controller.show(lights);
            }
        }
        records
    }

    /// The lights bring-up sets are the toggles it is handed.
    #[test]
    fn bring_up_shows_the_boot_toggles() {
        let mut controller = fresh();
        controller.bring_up(NUM_LOCK, &mut bounded).unwrap();
        let keyboard = controller.io().keyboard.as_ref().unwrap();
        assert_eq!(keyboard.lights, NUM_LOCK_LIGHT);
        assert_eq!(lights(CAPS_LOCK | NUM_LOCK | SCROLL_LOCK), 0x07);
        assert_eq!(lights(CAPS_LOCK), CAPS_LOCK_LIGHT);
        assert_eq!(lights(SCROLL_LOCK), SCROLL_LOCK_LIGHT);
    }

    /// The lights exchange: 0xED, its acknowledgment, the argument, its acknowledgment — the
    /// replies claimed, key bytes in between passed on, a request mid-exchange dropped, a resend
    /// honoured; once idle, an acknowledgment is key data like any byte.
    #[test]
    fn the_lights_exchange_claims_its_replies() {
        let mut controller = Controller::new(SimController::new());
        assert!(controller.set_lights(CAPS_LOCK));
        assert_eq!(controller.io().writes, [(DATA, SET_LIGHTS)]);
        assert_eq!(controller.receive(0x1E), Received::Key(0x1E));
        assert!(!controller.set_lights(0), "mid-exchange: dropped");
        assert_eq!(controller.dropped(), 1);
        assert_eq!(controller.receive(RESEND), Received::Reply);
        assert_eq!(controller.receive(ACK), Received::Reply);
        assert_eq!(controller.receive(ACK), Received::Reply);
        assert_eq!(controller.exchange(), Exchange::Idle);
        assert_eq!(
            controller.io().writes,
            [
                (DATA, SET_LIGHTS),
                (DATA, SET_LIGHTS),
                (DATA, CAPS_LOCK_LIGHT)
            ]
        );
        assert_eq!(controller.receive(ACK), Received::Key(ACK));
        // A keyboard that keeps asking has the exchange abandoned.
        assert!(controller.set_lights(0));
        for _ in 0..RESENDS {
            assert_eq!(controller.receive(RESEND), Received::Reply);
        }
        assert_ne!(controller.exchange(), Exchange::Idle);
        assert_eq!(controller.receive(RESEND), Received::Reply);
        assert_eq!(controller.exchange(), Exchange::Idle);
    }

    /// End to end over the simulated controller: Caps Lock's make sets the lights through the
    /// exchange, whose replies never reach the producer, and the next letter is a capital.
    #[test]
    fn caps_lock_lights_the_keyboard_and_capitalizes() {
        let mut controller = fresh();
        controller.bring_up(0, &mut bounded).unwrap();
        let mut console = Console::new();
        controller.io().type_bytes(&[0x3A, 0xBA]);
        let records = pump(&mut controller, &mut console);
        assert_eq!(
            records
                .iter()
                .map(|r| (r.key_down, r.virtual_key_code, r.control_key_state))
                .collect::<Vec<_>>(),
            [
                (1, VK_CAPITAL.into(), CAPSLOCK_ON),
                (0, VK_CAPITAL.into(), CAPSLOCK_ON)
            ]
        );
        assert_eq!(
            controller.io().keyboard.as_ref().unwrap().lights,
            CAPS_LOCK_LIGHT
        );
        controller.io().type_bytes(&[0x1E, 0x9E]);
        let records = pump(&mut controller, &mut console);
        assert_eq!(records[0].char, u16::from(b'A'));
        assert_eq!(console.input.count(), 4);
        let _ = SimKeyboard::new();
    }
}
