//! The PS/2 mouse behind the i8042's auxiliary port: its bring-up, IRQ 12, and the records its
//! packets make, handed to the mouse class driver.
//!
//! Bring-up's mouse part, polled, as Windows 2000's i8042prt sets the mouse up (every byte to the
//! mouse behind the controller's 0xD4, each acknowledged with 0xFA): the auxiliary interface
//! enabled (0xA8); the mouse reset (0xFF: 0xFA, then 0xAA once its self-test passes, then its ID,
//! 0x00); the IntelliMouse knock, sample rates 200, 100 and 80 set in a row, then Get ID (0xF2),
//! which a wheel mouse answers 0x03 and from then on sends 4-byte packets; the resolution set to
//! 8 counts per millimetre (0xE8 0x03) and the sample rate to 60 reports a second (0xF3 60),
//! i8042prt's defaults; and, last of bring-up's device work, reporting enabled (0xF4). Nothing
//! answering the reset means no mouse: a normal outcome, as a missing keyboard is.
//!
//! The interrupt object claims vector 0x3C (IRQ 12, 0x30 + the line on today's PIC HAL) at the
//! [`MOUSE`] level (15 on the standard PC: 27 less the IRQ, as the keyboard's 26 is). Its service
//! routine reads the one waiting byte when the status says it is the mouse's (bit 5), puts it in a
//! byte ring of its own, and queues the DPC; the DPC, under its own drain interlock (i8042prt's
//! DpcInterlockMouse), takes the bytes out in order, assembles the packets ([`super::packet`]) and
//! hands the records they make to the class service ([`crate::input::mouclass`]) as one run. The
//! service routine reaches only the ports and the ring; the assembler is the mouse's device
//! extension's, which the DPC owns at the dispatch level.
//!
//! [`MOUSE`]: crate::interrupt::irql::MOUSE

use super::controller::{Controller, Port, RESET, SELF_TEST_PASSED};
use crate::hal::Io;

/// Mouse commands: set the resolution (one argument byte follows), get the ID, set the sample rate
/// (one argument byte follows), enable reporting.
pub const SET_RESOLUTION: u8 = 0xE8;
pub const GET_ID: u8 = 0xF2;
pub const SET_SAMPLE_RATE: u8 = 0xF3;
pub const ENABLE_REPORTING: u8 = 0xF4;

/// The sample rates of the IntelliMouse knock, in order.
pub const KNOCK: [u8; 3] = [200, 100, 80];
/// The ID a wheel mouse answers once knocked.
pub const WHEEL_ID: u8 = 0x03;
/// The resolution and sample rate bring-up sets: i8042prt's defaults (8 counts per millimetre,
/// 60 reports a second).
pub const RESOLUTION: u8 = 0x03;
pub const SAMPLE_RATE: u8 = 60;

/// The mouse's ISA line.
pub const LINE: u8 = 12;

/// IRQ 12's vector on the standard PC (the ACPI PC hands the line its own at connect).
pub const VECTOR: u8 = crate::hal::interrupt_vector(LINE);

/// The kernel option that has bring-up leave the auxiliary port unused: no mouse is looked for, and
/// the system has none (SM_MOUSEPRESENT 0, the cursor hidden until a program shows it), as on a
/// machine with no mouse plugged in, or Windows 2000's with its mouse class service disabled
/// (Start 4). The test harness boots with it unless a test drives the mouse, so the screens it
/// keeps show no cursor; `make run` boots without it.
pub const NO_MOUSE: &[u8] = b"nomouse";

/// How bring-up found the mouse.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mouse {
    /// Bring-up left the auxiliary port unused ([`NO_MOUSE`]).
    Unused,
    /// Nothing answered the reset: no mouse (or no auxiliary port).
    Absent,
    /// The reset answered with something else: the byte it sent.
    Failed(u8),
    /// It took the reset, then refused a command of its set-up.
    Refused,
    /// Reset and set up (its reporting enabled once bring-up ends): with a wheel or not.
    Ready { wheel: bool },
}

impl Mouse {
    pub fn is_ready(&self) -> bool {
        matches!(self, Mouse::Ready { .. })
    }
}

impl<IoT: Io> Controller<IoT> {
    /// A command to the mouse, then its argument, each acknowledged.
    fn mouse_command(
        &mut self,
        command: u8,
        argument: u8,
        expired: &mut impl FnMut(u32) -> bool,
    ) -> bool {
        self.polled_send(Port::Aux, command, expired)
            && self.polled_send(Port::Aux, argument, expired)
    }

    /// Bring-up's mouse part up to its reporting (see the module's description), polled.
    pub(super) fn reset_mouse(&mut self, expired: &mut impl FnMut(u32) -> bool) -> Mouse {
        if !(self.command(super::controller::ENABLE_AUX)
            && self.polled_send(Port::Aux, RESET, expired))
        {
            return Mouse::Absent;
        }
        match self.poll(Port::Aux, expired) {
            Some(SELF_TEST_PASSED) => {}
            Some(other) => return Mouse::Failed(other),
            None => return Mouse::Absent,
        }
        // The reset's ID: a mouse that just reset is a standard one.
        self.poll(Port::Aux, expired);
        let knocked = KNOCK
            .iter()
            .all(|&rate| self.mouse_command(SET_SAMPLE_RATE, rate, expired));
        let wheel = knocked
            && self.polled_send(Port::Aux, GET_ID, expired)
            && self.poll(Port::Aux, expired) == Some(WHEEL_ID);
        if !(self.mouse_command(SET_RESOLUTION, RESOLUTION, expired)
            && self.mouse_command(SET_SAMPLE_RATE, SAMPLE_RATE, expired))
        {
            return Mouse::Refused;
        }
        Mouse::Ready { wheel }
    }

    /// Bring-up's last device work: a ready mouse's reporting enabled.
    pub(super) fn enable_mouse(
        &mut self,
        mouse: Mouse,
        expired: &mut impl FnMut(u32) -> bool,
    ) -> Mouse {
        match mouse {
            Mouse::Ready { .. } if !self.polled_send(Port::Aux, ENABLE_REPORTING, expired) => {
                Mouse::Refused
            }
            found => found,
        }
    }
}

#[cfg(target_arch = "x86")]
mod target {
    use super::super::controller::service as read_waiting;
    use super::super::packet::Packets;
    use super::super::ring::{ByteRing, DrainInterlock};
    use super::*;
    use crate::hal::Ports;
    use crate::input::mouclass::{MouseInputData, CONNECT};
    use crate::interrupt::dpc::{self, Dpc};
    use crate::interrupt::InterruptObject;
    use crate::level::{self, At, Dispatch, LevelCell, Mouse as MouseLevel};

    /// How many records the DPC hands the class service in one run at most.
    const RUN: usize = 8;

    /// The bytes the service routine reads, for the DPC: the one thing the two share.
    static RING: ByteRing = ByteRing::new();

    /// The mouse's device extension: the packet under way and the losses already reported. Once
    /// bring-up is over only the DPC touches it, so it is the dispatch level's.
    struct MouExtension {
        packets: Packets,
        reported_lost: u32,
        reported_resyncs: u32,
    }

    static EXTENSION: LevelCell<Dispatch, MouExtension> = LevelCell::new(MouExtension {
        packets: Packets::new(false),
        reported_lost: 0,
        reported_resyncs: 0,
    });
    /// The mouse's interrupt: IRQ 12, served at the mouse's level.
    static OBJECT: InterruptObject = InterruptObject::at_mouse(service, 0, VECTOR, false, false);
    static DPC: Dpc = Dpc::new(input_routine, 0);
    /// The DPC's drain, one processor at a time.
    static DRAIN: DrainInterlock = DrainInterlock::new();

    /// The service routine: runs claimed at the mouse's level, holding its object's lock. The one
    /// mouse byte read ends the interrupt; everything else is the DPC's.
    fn service(mouse: &mut At<MouseLevel>, _context: usize) -> bool {
        if let Some(byte) = read_waiting(&mut Ports, Port::Aux) {
            RING.push(byte);
            dpc::enqueue_at(mouse, &DPC, 0, 0);
        }
        true
    }

    /// The DPC: the ring's bytes in order, assembled into packets, their records to the class.
    fn input_routine(dispatch: &mut At<Dispatch>, _: &Dpc, _context: usize, _: usize, _: usize) {
        DRAIN.run(|| drain_ring(dispatch));
    }

    /// The DPC's drain: the ring's bytes in order, the records handed over a run at a time, then
    /// the losses.
    fn drain_ring(dispatch: &mut At<Dispatch>) {
        let mut run = [MouseInputData::default(); RUN];
        let mut count = 0;
        while let Some(byte) = RING.pop() {
            let now = crate::interrupt::clock::interrupt_time();
            let mut extension = EXTENSION.get(dispatch);
            let Some(record) = extension.packets.take(byte, now) else {
                continue;
            };
            #[cfg(feature = "test-hooks")]
            if crate::boot::testhook::is(crate::boot::testhook::Hook::MouseSmoke) {
                log_packet(extension.packets.bytes());
            }
            drop(extension);
            run[count] = record;
            count += 1;
            if count == RUN {
                (CONNECT.class_service)(dispatch, &run);
                count = 0;
            }
        }
        if count > 0 {
            (CONNECT.class_service)(dispatch, &run[..count]);
        }
        let lost = RING.lost();
        let mut extension = EXTENSION.get(dispatch);
        let resyncs = extension.packets.resyncs();
        if (lost, resyncs) != (extension.reported_lost, extension.reported_resyncs) {
            crate::klog!(
                Debug,
                "mouse",
                "mouse: {} byte(s) lost to a full ring, {} passed over to resynchronise",
                lost.wrapping_sub(extension.reported_lost),
                resyncs.wrapping_sub(extension.reported_resyncs)
            );
            extension.reported_lost = lost;
            extension.reported_resyncs = resyncs;
        }
    }

    /// The `mouse-smoke` diagnostic's line for a packet.
    #[cfg(feature = "test-hooks")]
    fn log_packet(bytes: &[u8]) {
        match bytes {
            [first, x, y] => {
                crate::klog!(Debug, "mouse", "mouse: packet {first:02x} {x:02x} {y:02x}")
            }
            [first, x, y, z] => crate::klog!(
                Debug,
                "mouse",
                "mouse: packet {first:02x} {x:02x} {y:02x} {z:02x}"
            ),
            _ => {}
        }
    }

    /// Connect IRQ 12 for the mouse bring-up found ready; reports what it found on COM1.
    pub(in crate::hw::i8042) fn start(found: Mouse) {
        let Mouse::Ready { wheel } = found else {
            match found {
                Mouse::Unused => crate::klog!(
                    Debug,
                    "mouse",
                    sos,
                    "mouse: the auxiliary port left unused (nomouse)"
                ),
                Mouse::Failed(byte) => crate::klog!(
                    Screen,
                    "mouse",
                    "mouse: the mouse's self-test answered {:#04x}",
                    byte
                ),
                Mouse::Refused => {
                    crate::klog!(Screen, "mouse", "mouse: the mouse refused its set-up")
                }
                _ => crate::klog!(Debug, "mouse", sos, "mouse: no mouse answered the reset"),
            }
            return;
        };
        level::raised::<Dispatch, _>(|dispatch| {
            EXTENSION.get(dispatch).packets = Packets::new(wheel);
        });
        // The class knows the mouse from now on (SM_MOUSEPRESENT), before its first record.
        crate::input::mouclass::connect(crate::input::mouclass::MouseAttributes::i8042(wheel));
        assert!(
            crate::interrupt::connect_line(&OBJECT, LINE),
            "connecting the mouse interrupt failed"
        );
        crate::klog!(
            Debug,
            "mouse",
            sos,
            "mouse: mouse ready on IRQ 12 ({})",
            if wheel { "wheel" } else { "no wheel" }
        );
    }
}

#[cfg(target_arch = "x86")]
pub(super) use target::start;

#[cfg(test)]
mod tests {
    use std::vec::Vec;

    use super::super::controller::*;
    use super::super::keyboard::{Keyboard, SET_LIGHTS};
    use super::super::packet::Packets;
    use super::super::sim::{SimController, SimMouse};
    use super::*;
    use crate::input::mouclass::{MouseInputData, MOUSE_LEFT_BUTTON_DOWN, MOUSE_WHEEL};

    /// A wait that gives up after a few empty polls.
    fn bounded(attempt: u32) -> bool {
        attempt >= 8
    }

    /// A controller whose mouse has a wheel (`Some(true)`), none (`Some(false)`), or is absent.
    fn with_mouse(mouse: Option<bool>) -> Controller<SimController> {
        let mut sim = SimController::new();
        sim.mouse = mouse.map(SimMouse::new);
        Controller::new(sim)
    }

    /// The bytes the mouse took, as bring-up sends them for a wheel mouse.
    const SET_UP: [u8; 13] = [
        RESET,
        SET_SAMPLE_RATE,
        200,
        SET_SAMPLE_RATE,
        100,
        SET_SAMPLE_RATE,
        80,
        GET_ID,
        SET_RESOLUTION,
        RESOLUTION,
        SET_SAMPLE_RATE,
        SAMPLE_RATE,
        ENABLE_REPORTING,
    ];

    /// The service routines over the simulated controller: each port's bytes, in order.
    fn serve(controller: &mut Controller<SimController>) -> (Vec<u8>, Vec<u8>) {
        let (mut keys, mut aux) = (Vec::new(), Vec::new());
        loop {
            if let Some(byte) = service(controller.io(), Port::Keyboard) {
                keys.push(byte);
            } else if let Some(byte) = service(controller.io(), Port::Aux) {
                aux.push(byte);
            } else {
                return (keys, aux);
            }
        }
    }

    /// Bring-up with a wheel mouse: both interfaces disabled, the configuration read, the mouse
    /// reset, knocked, its resolution and rate set; the keyboard reset; the mouse's reporting
    /// enabled; then the configuration written with both interrupts on and both clocks running.
    #[test]
    fn bring_up_finds_a_wheel_mouse_and_enables_both_interrupts() {
        let mut controller = with_mouse(Some(true));
        let found = controller.bring_up(0, &mut bounded).unwrap();
        assert_eq!(
            (found.keyboard, found.mouse),
            (Keyboard::Ready, Mouse::Ready { wheel: true })
        );
        let sim = controller.io();
        let mouse = sim.mouse.as_ref().unwrap();
        assert_eq!(mouse.taken, SET_UP);
        assert!(mouse.reporting);
        assert_eq!(
            (mouse.resolution, mouse.sample_rate),
            (RESOLUTION, SAMPLE_RATE)
        );
        assert_eq!(sim.keyboard.as_ref().unwrap().taken, [RESET, SET_LIGHTS, 0]);
        let commands = sim.commands();
        assert_eq!(
            commands[..4],
            [
                DISABLE_KEYBOARD,
                DISABLE_AUX,
                READ_CONFIGURATION,
                ENABLE_AUX
            ]
        );
        assert_eq!(commands[commands.len() - 1], WRITE_CONFIGURATION);
        assert_eq!(
            commands.iter().filter(|&&c| c == WRITE_AUX).count(),
            13,
            "each mouse byte behind 0xD4"
        );
        assert_eq!(
            sim.configuration,
            TRANSLATION | MOUSE_INTERRUPT | KEYBOARD_INTERRUPT | 0x04,
            "both interrupts on, both clocks running, translation as found"
        );
        assert!(sim.output.is_empty(), "nothing left waiting");
    }

    /// A mouse without a wheel answers the knock's Get ID with 0x00: 3-byte packets.
    #[test]
    fn a_mouse_without_a_wheel_answers_the_knock_with_its_standard_id() {
        let mut controller = with_mouse(Some(false));
        let found = controller.bring_up(0, &mut bounded).unwrap();
        assert_eq!(found.mouse, Mouse::Ready { wheel: false });
        assert_eq!(controller.io().mouse.as_ref().unwrap().id, 0);
    }

    /// No mouse: nothing answers the reset, the mouse's interrupt is left off and its clock
    /// stopped; the keyboard comes up as before.
    #[test]
    fn no_mouse_is_a_normal_outcome() {
        let mut controller = with_mouse(None);
        let found = controller.bring_up(0, &mut bounded).unwrap();
        assert_eq!(
            (found.keyboard, found.mouse),
            (Keyboard::Ready, Mouse::Absent)
        );
        assert_eq!(
            controller.io().configuration,
            TRANSLATION | KEYBOARD_INTERRUPT | AUX_DISABLED | 0x04
        );
        let mut failing = with_mouse(Some(true));
        failing.io().mouse.as_mut().unwrap().self_test = 0xFC;
        assert_eq!(
            failing.bring_up(0, &mut bounded).unwrap().mouse,
            Mouse::Failed(0xFC)
        );
        assert_eq!(
            failing.io().configuration & (MOUSE_INTERRUPT | AUX_DISABLED),
            AUX_DISABLED
        );
    }

    /// The auxiliary port left unused (the `nomouse` option): no byte reaches the mouse, its
    /// interrupt is left off and its clock stopped; the keyboard comes up as before.
    #[test]
    fn an_unused_aux_port_looks_for_no_mouse() {
        let mut controller = with_mouse(Some(true));
        controller.leave_aux_unused();
        let found = controller.bring_up(0, &mut bounded).unwrap();
        assert_eq!(
            (found.keyboard, found.mouse),
            (Keyboard::Ready, Mouse::Unused)
        );
        let sim = controller.io();
        assert!(sim.mouse.as_ref().unwrap().taken.is_empty());
        assert!(!sim.commands().contains(&ENABLE_AUX));
        assert_eq!(
            sim.configuration,
            TRANSLATION | KEYBOARD_INTERRUPT | AUX_DISABLED | 0x04
        );
    }

    /// A keystroke during the mouse's set-up is passed over by the mouse's polled exchange, and a
    /// mouse that asks for a byte again is sent it again.
    #[test]
    fn the_mouse_exchange_passes_over_keyboard_bytes_and_honours_resends() {
        let mut controller = with_mouse(Some(true));
        controller.io().mouse.as_mut().unwrap().resends = 1;
        controller.io().keystroke_during_aux = Some(0x1E);
        let found = controller.bring_up(0, &mut bounded).unwrap();
        assert_eq!(found.mouse, Mouse::Ready { wheel: true });
        assert_eq!(controller.io().mouse.as_ref().unwrap().taken, SET_UP);
    }

    /// After bring-up, the mouse's packets reach the aux service routine only, the keyboard's
    /// bytes the keyboard's, interleaved as they came; a wheel packet's record turns the wheel.
    #[test]
    fn each_service_routine_takes_only_its_own_devices_bytes() {
        let mut controller = with_mouse(Some(true));
        controller.bring_up(0, &mut bounded).unwrap();
        controller.io().move_mouse(3, -2, 1, -1);
        controller.io().type_bytes(&[0x1E]);
        controller.io().move_mouse(0, 0, 0, 0);
        let (keys, aux) = serve(&mut controller);
        assert_eq!(keys, [0x1E]);
        assert_eq!(aux, [0x29, 0x03, 0xFE, 0xFF, 0x08, 0x00, 0x00, 0x00]);
        let mut packets = Packets::new(true);
        let records: Vec<MouseInputData> = aux.iter().filter_map(|&b| packets.take(b, 0)).collect();
        assert_eq!(records.len(), 2);
        assert_eq!(
            (records[0].last_x, records[0].last_y),
            (3, 2),
            "y grows downward"
        );
        assert_eq!(
            records[0].button_flags,
            MOUSE_LEFT_BUTTON_DOWN | MOUSE_WHEEL
        );
        assert_eq!(records[0].button_data as i16, 120);
    }
}
