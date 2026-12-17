//! The simulated UHCI controller the host tests run the driver over (shared with the hub,
//! enumeration and mass-storage slices' tests), in four parts:
//!
//! - [`regs`]: the register file reached through [`Io`](super::Io), every write logged, and the
//!   controller's own reset and run model (UHCI 1.1 section 2.1: GRESET held by software, HCRESET
//!   self-clearing back to the defaults, HCHalted following Run/Stop, USBSTS write-1-to-clear, a
//!   schedule run only by a reset, configured, running controller);
//! - [`port`]: the root ports' PORTSC, modelled on the UHCI specification — the real bit layout, a
//!   Port Reset that software holds and releases, and a device reachable only through a properly
//!   reset, enabled, running port;
//! - [`schedule`]: the schedule walker, which runs the frame list's queue heads and TDs as the
//!   controller does (UHCI 1.1 sections 3.2-3.4) and answers them as the simulated device;
//! - [`hub`]: a simulated external hub answering the hub-class requests.
//!
//! The simulated controller keeps simulated time: the driver's waits ([`Delay`]) advance it, so
//! the tests assert on how long a sequence held a bit and nothing sleeps. While the controller
//! runs (USBCMD Run/Stop set), every simulated millisecond of a wait also runs one frame, as the
//! real controller's frame counter moves on in real time.

use std::collections::VecDeque;
use std::vec::Vec;

use super::delay::Delay;
use super::{CMD_RUN, USBCMD};

mod hub;
mod port;
mod regs;
mod schedule;

use hub::SimHub;
pub use port::DEVICE_RESET_US;
pub use schedule::Fault;

// The Sim is a host-test type whose schedule views point at the test's own arrays, valid for
// the Sim's whole lifetime; the tests are single-threaded, so the raw views may cross threads.
unsafe impl Send for Sim {}

pub struct Sim {
    pub base: u16,
    pub regs: [u16; 16],
    pub writes: Vec<(u16, u16)>,
    pub stuck_reset: bool,
    /// How long the controller takes to halt once Run/Stop is cleared, in simulated µs.
    pub halt_delay_us: u64,
    /// Each GRESET the driver cleared: when it was set and how long it was held (simulated µs).
    pub greset_holds: Vec<(u64, u64)>,
    /// The register and reset model's own state ([`regs`]).
    state: regs::State,
    /// Simulated time, in µs: advanced by the driver's waits only.
    now_us: u64,
    /// The root ports' model.
    ports: port::RootPorts,
    sched: Option<schedule::Schedule>,
    fault: Option<Fault>,
    /// The actual length the simulated device moves on the next DATA TD (None = the full
    /// max length; a short packet writes back fewer bytes than the TD's max length).
    short_packet: Option<u32>,
    /// The responses the simulated device sends back on the IN DATA TDs, in order: each retired
    /// IN data-stage TD consumes the next one and gets its bytes written into the TD's buffer.
    responses: VecDeque<Vec<u8>>,
    /// The simulated external hub, when the test attached one: it answers the hub-class
    /// requests instead of the queued responses.
    hub: Option<SimHub>,
    /// Per device address, the toggle the next endpoint-0 data-stage TD must carry (DATA1
    /// when true): Some from a retired SETUP until the status stage retires or a stage faults,
    /// None outside a control transfer.
    control_toggle: [Option<bool>; 128],
    /// How many endpoint-0 TDs the simulated device refused for carrying the wrong toggle.
    pub toggle_mismatches: u32,
    /// How many more packets (other than SETUP) the simulated device NAKs.
    naks: u32,
    /// The tokens of the TDs the simulated controller retired (cleanly, short or failed), in
    /// order: the transactions the device saw complete.
    pub retired: Vec<u32>,
    /// Simulated time since the last frame a wait ran, in µs.
    frame_us: u64,
}

/// A frame's length in µs: the frame counter moves on once a millisecond.
const FRAME_US: u64 = 1_000;

impl Sim {
    pub fn new(base: u16) -> Self {
        Sim {
            base,
            regs: [0; 16],
            writes: Vec::new(),
            stuck_reset: false,
            halt_delay_us: 0,
            greset_holds: Vec::new(),
            state: regs::State::default(),
            now_us: 0,
            ports: port::RootPorts::default(),
            sched: None,
            fault: None,
            short_packet: None,
            responses: VecDeque::new(),
            hub: None,
            control_toggle: [None; 128],
            toggle_mismatches: 0,
            naks: 0,
            retired: Vec::new(),
            frame_us: 0,
        }
    }

    /// Simulated time, in µs since the Sim was made.
    pub fn now_us(&self) -> u64 {
        self.now_us
    }
}

/// The driver's waits advance simulated time, running a frame per millisecond while the
/// controller runs.
impl Delay for Sim {
    fn delay_us(&mut self, microseconds: u32) {
        self.now_us += u64::from(microseconds);
        if self.regs[USBCMD as usize / 2] & CMD_RUN == 0 {
            return;
        }
        self.frame_us += u64::from(microseconds);
        while self.frame_us >= FRAME_US {
            self.frame_us -= FRAME_US;
            self.run_frame();
        }
    }
}
