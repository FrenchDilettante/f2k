//! The simulated external hub ([`SimHub`], attached with [`Sim::attach_hub`]): it answers the
//! hub-class control requests (recipient "other") against its downstream ports' state —
//! GET_PORT_STATUS reads it, SET_FEATURE/CLEAR_FEATURE move it — while the device requests
//! (recipient "device") keep coming from the queued responses, so the hub driver's host tests
//! run a whole hub tree over one simulated controller.

use std::vec::Vec;

use super::{Fault, Sim};
use crate::hw::usb::hub::{
    HUB_C_PORT_CONNECTION,
    HUB_C_PORT_ENABLE,
    HUB_C_PORT_OVER_CURRENT,
    HUB_C_PORT_RESET,
    HUB_PORT_CONNECTION,
    HUB_PORT_ENABLE,
    HUB_PORT_OVER_CURRENT,
    HUB_PORT_POWER,
    HUB_PORT_RESET,
};

/// How many downstream ports the simulated hub can carry.
pub const SIM_HUB_PORTS: usize = 8;

/// One simulated hub's downstream port state, in the hub class's port-status layout (the
/// GET_PORT_STATUS one, not the root hub's PORTSC one).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SimHubPort {
    pub connected: bool,
    pub powered: bool,
    pub enabled: bool,
    pub reset_in_progress: bool,
    pub over_current: bool,
    /// The C_PORT_* change bits currently latched.
    pub change: u16,
    /// How many GET_PORT_STATUS reads saw the reset in progress: the reset completes on the
    /// second poll, as a real hub's 10 ms reset spans a few of the host's polls.
    reset_polls: u8,
}

/// The simulated external hub: the hub-class SETUP packets (recipient "other") are answered
/// against the downstream ports' state; the response for a request with a DATA IN stage is
/// stashed in `pending` and the next IN data-stage TD carries it, like the device's data
/// landing in the TD's buffer.
#[derive(Clone, Debug, Default)]
pub struct SimHub {
    /// The hub's downstream port count (bNbrPorts of its hub class descriptor).
    pub port_count: u8,
    /// The bNbrPorts the hub class descriptor reports (the tests may script a count larger
    /// than the modeled port array, to pin the driver's clamping).
    descriptor_ports: u8,
    /// Scripted: the next SET_FEATURE PORT_RESET is refused (the SETUP TD retires stalled).
    fail_reset: bool,
    pub ports: [SimHubPort; SIM_HUB_PORTS],
    pub(super) pending: Option<Vec<u8>>,
}

impl Sim {
    /// Attach a simulated external hub with `port_count` downstream ports (its hub class
    /// descriptor reports the count, wHubCharacteristics 0: ganged power, no over-current
    /// reporting per port — the power-on is ganged like the real one's).
    pub fn attach_hub(&mut self, port_count: u8) {
        assert!(port_count as usize <= SIM_HUB_PORTS);
        self.hub = Some(SimHub {
            port_count,
            descriptor_ports: port_count,
            fail_reset: false,
            ..SimHub::default()
        });
    }

    /// Script the bNbrPorts the hub class descriptor reports (the modeled port array stays
    /// [`SIM_HUB_PORTS`] wide; ports beyond it read as empty and ignore feature requests).
    pub fn hub_set_descriptor_ports(&mut self, ports: u8) {
        self.hub.as_mut().expect("no hub attached").descriptor_ports = ports;
    }

    /// Script the hub to refuse the next SET_FEATURE PORT_RESET (a stall).
    pub fn hub_fail_reset(&mut self) {
        self.hub.as_mut().expect("no hub attached").fail_reset = true;
    }

    /// Script a downstream port's connection: a connect or a disconnect both latch
    /// C_PORT_CONNECTION (the status change either way); a disconnect drops the enable too.
    pub fn hub_set_connected(&mut self, port: u8, connected: bool) {
        let hub = self.hub.as_mut().expect("no hub attached");
        let state = &mut hub.ports[port as usize - 1];
        state.connected = connected;
        state.change |= HUB_C_PORT_CONNECTION;
        if !connected {
            state.enabled = false;
        }
    }

    /// Script a downstream port's over-current (latches C_PORT_OVER_CURRENT).
    pub fn hub_set_over_current(&mut self, port: u8) {
        let hub = self.hub.as_mut().expect("no hub attached");
        let state = &mut hub.ports[port as usize - 1];
        state.over_current = true;
        state.change |= HUB_C_PORT_OVER_CURRENT;
    }

    /// Answer one hub-class SETUP packet against the simulated hub: stash the DATA IN response
    /// for a request with one, or move the addressed port's state for SET/CLEAR_FEATURE.
    /// False when the packet is not a hub-class request (recipient other) or no hub is
    /// attached, so the caller falls back to the queued device responses.
    pub(super) fn hub_class_request(&mut self, setup: &[u8; 8]) -> bool {
        let (bm, req, w_value, w_index) = (
            setup[0],
            setup[1],
            u16::from_le_bytes([setup[2], setup[3]]),
            u16::from_le_bytes([setup[4], setup[5]]),
        );
        // Set when the hub refuses a PORT_RESET (scripted): the SETUP TD retires stalled.
        let mut stall_reset = false;
        {
            let Some(hub) = self.hub.as_mut() else {
                return false;
            };
            // GET_DESCRIPTOR, hub class, is device-recipient (0xA0 — the hub itself answers
            // it); the port-directed class requests are other-recipient (0xA3 IN, 0x23 OUT).
            if bm == 0xA0 && req == 0x06 && w_value >> 8 == 0x29 {
                // bLength, 0x29, bNbrPorts, wHubCharacteristics (ganged power),
                // bPwrOn2PwrGood, bHubContrCurrent, the two port bitmaps.
                hub.pending = Some(std::vec![
                    0x09,
                    0x29,
                    hub.descriptor_ports,
                    0x00,
                    0x00,
                    0x64,
                    0x00,
                    0x00,
                    0xFF,
                ]);
                return true;
            }
            if bm & 0x1F != 0x03 {
                // Not a request to the other (port) recipient.
                return false;
            }
            // The addressed port, when the descriptor reports more ports than are modeled:
            // beyond the array the port reads as empty and ignores feature requests.
            let port = w_index
                .checked_sub(1)
                .and_then(|i| hub.ports.get_mut(i as usize));
            match (bm, req) {
                // GET_STATUS on a port: the port's status/change word pair, completing a reset
                // in progress on the second poll (the port comes out enabled, C_PORT_RESET
                // and C_PORT_ENABLE latched).
                (0xA3, 0x00) if w_index >= 1 => {
                    let (mut status, mut change) = (0u16, 0u16);
                    if let Some(port) = port {
                        if port.reset_in_progress {
                            port.reset_polls += 1;
                            if port.reset_polls >= 2 {
                                port.reset_in_progress = false;
                                port.enabled = true;
                                port.change |= HUB_C_PORT_RESET | HUB_C_PORT_ENABLE;
                            }
                        }
                        if port.connected {
                            status |= HUB_PORT_CONNECTION;
                        }
                        if port.enabled {
                            status |= HUB_PORT_ENABLE;
                        }
                        if port.over_current {
                            status |= HUB_PORT_OVER_CURRENT;
                        }
                        if port.reset_in_progress {
                            status |= HUB_PORT_RESET;
                        }
                        if port.powered {
                            status |= HUB_PORT_POWER;
                        }
                        change = port.change;
                    }
                    hub.pending = Some(std::vec![
                        status as u8,
                        (status >> 8) as u8,
                        change as u8,
                        (change >> 8) as u8,
                    ]);
                }
                // GET_STATUS on the hub itself: no hub-local status.
                (0xA0, 0x00) => {
                    hub.pending = Some(std::vec![0, 0, 0, 0]);
                }
                // SET_FEATURE on a port: PORT_POWER (ganged: every port), PORT_RESET (in
                // progress until the second status poll), PORT_OVER_CURRENT, PORT_ENABLE.
                (0x23, 0x03) if w_index >= 1 => {
                    if w_value == 4 && hub.fail_reset {
                        hub.fail_reset = false;
                        stall_reset = true;
                    }
                    match w_value {
                        8 => {
                            for state in hub.ports.iter_mut() {
                                state.powered = true;
                            }
                        }
                        _ => {
                            if let Some(port) = port {
                                match w_value {
                                    4 => {
                                        port.reset_in_progress = true;
                                        port.reset_polls = 0;
                                    }
                                    3 => {
                                        port.over_current = true;
                                        port.change |= HUB_C_PORT_OVER_CURRENT;
                                    }
                                    1 => {
                                        port.enabled = true;
                                        port.change |= HUB_C_PORT_ENABLE;
                                    }
                                    _ => {}
                                }
                            }
                        }
                    }
                }
                // CLEAR_FEATURE on a port: the C_PORT_* change bits.
                (0x23, 0x01) if w_index >= 1 => {
                    if let Some(port) = port {
                        match w_value {
                            16 => port.change &= !HUB_C_PORT_CONNECTION,
                            17 => port.change &= !HUB_C_PORT_ENABLE,
                            19 => {
                                port.change &= !HUB_C_PORT_OVER_CURRENT;
                                port.over_current = false;
                            }
                            20 => port.change &= !HUB_C_PORT_RESET,
                            _ => {}
                        }
                    }
                }
                // Any other hub-class request: acknowledged, no data stage.
                _ => {}
            }
        }
        if stall_reset {
            // The hub refused the reset: the SETUP TD retires with the stall bit.
            self.fault = Some(Fault::Stall);
        }
        true
    }
}
