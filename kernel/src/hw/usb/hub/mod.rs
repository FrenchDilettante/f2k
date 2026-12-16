//! The hub driver, in three files:
//!
//! - this one: the root hub's port bring-up ([`bring_up_ports`]) — power on each root-hub port,
//!   read its status/control, report connect and status-change, then reset and enable the port.
//! - [`class`]: the hub class (USB 2.0 §11) over the landed control-transfer seam — the request
//!   framing and feature selectors, the hub class descriptor and the per-port status reads, the
//!   port paths and the steps the sequences report ([`HubStep`]).
//! - [`discover`]: the external hubs — a device that enumerates as a hub (bDeviceClass 0x09) gets
//!   its downstream ports powered, reset and enabled ([`bring_up_hub`], per-port status polled
//!   through GET_PORT_STATUS, the status-change path), and each downstream port with a connected
//!   device is recursed into ([`discover`]), so a device behind any number of hubs is enumerated
//!   (GET_DESCRIPTOR/SET_ADDRESS/SET_CONFIGURATION through [`super::r#enum::enumerate_device`]).
//!
//! The sequences run over any [`HostController`] ([`crate::hw::usb::HostController`]), so the
//! host tests drive them through a UHCI register machine over a simulated register file with a
//! simulated hub attached, and the target through the claimed controller. A hub's status-change
//! endpoint (interrupt-IN) is a later slice: the seam runs control transfers only, so the port
//! status changes are polled with GET_PORT_STATUS and reported as they are found. The hub's
//! transaction translator is not driven explicitly — the hubs the target attaches report
//! single-TT (wHubCharacteristics/the device protocol say so), so no split transactions are
//! needed on the full-speed path.

pub mod class;
pub mod discover;

use core::fmt;

pub use class::*;
pub use discover::*;

use super::HostController;

/// One port bring-up step, reported as the sequence runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PortStep {
    /// The port was powered on.
    Powered { port: u8 },
    /// The port's status/control as read after power-on.
    Status { port: u8, status: u16 },
    /// A device is connected to the port (and whether it is low speed).
    Connected { port: u8, low_speed: bool },
    /// The port's connect status changed.
    StatusChange { port: u8 },
    /// The port reset completed or not.
    Reset { port: u8, completed: bool },
    /// The port is enabled after the reset, or not.
    Enabled { port: u8, enabled: bool },
}

impl PortStep {
    /// The port the step is about (1-based).
    pub const fn port(&self) -> u8 {
        match self {
            PortStep::Powered { port }
            | PortStep::Status { port, .. }
            | PortStep::Connected { port, .. }
            | PortStep::StatusChange { port }
            | PortStep::Reset { port, .. }
            | PortStep::Enabled { port, .. } => *port,
        }
    }
}

impl fmt::Display for PortStep {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PortStep::Powered { .. } => f.write_str("powered"),
            PortStep::Status { status, .. } => write!(f, "portsc {status:#06x}"),
            PortStep::Connected { low_speed, .. } => {
                if *low_speed {
                    f.write_str("device connected (low speed)")
                } else {
                    f.write_str("device connected")
                }
            }
            PortStep::StatusChange { .. } => f.write_str("connect status change"),
            PortStep::Reset { completed, .. } => {
                write!(f, "reset {}", if *completed { "done" } else { "stuck" })
            }
            PortStep::Enabled { enabled, .. } => {
                write!(f, "{}", if *enabled { "enabled" } else { "not enabled" })
            }
        }
    }
}

/// What the port bring-up found: how many ports the root hub carries, and how many have a
/// device connected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PortsUp {
    /// The root hub's port count.
    pub ports: u8,
    /// The ports with a device connected.
    pub connected: u8,
}

/// Bring up the root hub's ports, one by one: power the port on, read its status/control and
/// report it (connect and status-change included), reset the port, then enable it and report
/// the result. Each step goes through `report` as it happens. The ports are 1-based, from 1 to
/// the controller's port count.
pub fn bring_up_ports<HC: HostController + ?Sized>(
    controller: &mut HC,
    report: &mut dyn FnMut(PortStep),
) -> PortsUp {
    let ports = controller.port_count();
    let mut connected = 0;
    for port in 1..=ports {
        controller.port_power(port, true);
        report(PortStep::Powered { port });

        let status = controller.port_status(port);
        report(PortStep::Status {
            port,
            status: status.raw(),
        });
        if status.connect_change() {
            report(PortStep::StatusChange { port });
        }
        if status.connected() {
            connected += 1;
            report(PortStep::Connected {
                port,
                low_speed: status.low_speed(),
            });
        }

        let completed = controller.port_reset(port);
        report(PortStep::Reset { port, completed });

        let enabled = if completed {
            controller.port_enable(port, true);
            controller.port_status(port).enabled()
        } else {
            false
        };
        report(PortStep::Enabled { port, enabled });
    }
    PortsUp { ports, connected }
}

#[cfg(test)]
mod tests {
    use std::vec::Vec;

    use super::*;
    use crate::hal::Io;
    use crate::hw::usb::uhci::sim::Sim;
    use crate::hw::usb::uhci::{portsc, Uhci, ROOT_HUB_PORTS};
    use crate::hw::usb::{
        PORT_CONNECT_CHANGE,
        PORT_CURRENT_CONNECT,
        PORT_ENABLED,
        PORT_POWER,
        PORT_RESET,
    };

    /// The port bring-up powers each port, reads and reports its status (connect and
    /// status-change included), resets it, then enables it — in that order per port, and the
    /// port writes go out in that order too.
    #[test]
    fn the_port_bring_up_pins_the_power_reset_enable_sequence_and_the_reports() {
        let mut sim = Sim::new(0xC000);
        // Port 1 has a device connected (with a pending connect change); port 2 is empty.
        sim.set_portsc(1, PORT_CURRENT_CONNECT | PORT_CONNECT_CHANGE);
        sim.set_portsc(2, 0);
        let mut uhci = Uhci::new(&mut sim, 0xC000);

        let mut steps = Vec::new();
        let up = bring_up_ports(&mut uhci, &mut |step| steps.push(step));

        assert_eq!(
            up,
            PortsUp {
                ports: ROOT_HUB_PORTS,
                connected: 1
            }
        );
        assert_eq!(
            steps,
            [
                PortStep::Powered { port: 1 },
                PortStep::Status {
                    port: 1,
                    status: PORT_CURRENT_CONNECT | PORT_CONNECT_CHANGE | PORT_POWER
                },
                PortStep::StatusChange { port: 1 },
                PortStep::Connected {
                    port: 1,
                    low_speed: false
                },
                PortStep::Reset {
                    port: 1,
                    completed: true
                },
                PortStep::Enabled {
                    port: 1,
                    enabled: true
                },
                PortStep::Powered { port: 2 },
                PortStep::Status {
                    port: 2,
                    status: PORT_POWER
                },
                PortStep::Reset {
                    port: 2,
                    completed: true
                },
                PortStep::Enabled {
                    port: 2,
                    enabled: true
                },
            ]
        );

        // The port writes, in order: power on (no reset bit), the reset bit set, then the
        // enable bit set — per port.
        let port_writes: Vec<(u16, u16)> = sim
            .writes
            .iter()
            .filter(|(offset, _)| *offset == portsc(1) || *offset == portsc(2))
            .copied()
            .collect();
        assert_eq!(
            port_writes,
            [
                (portsc(1), PORT_CURRENT_CONNECT | PORT_POWER),
                (portsc(1), PORT_CURRENT_CONNECT | PORT_POWER | PORT_RESET),
                (portsc(1), PORT_CURRENT_CONNECT | PORT_POWER | PORT_ENABLED),
                (portsc(2), PORT_POWER),
                (portsc(2), PORT_POWER | PORT_RESET),
                (portsc(2), PORT_POWER | PORT_ENABLED),
            ]
        );
        let power = port_writes
            .iter()
            .position(|&(offset, value)| {
                offset == portsc(1) && value & PORT_POWER != 0 && value & PORT_RESET == 0
            })
            .unwrap();
        let reset = port_writes
            .iter()
            .position(|&(offset, value)| offset == portsc(1) && value & PORT_RESET != 0)
            .unwrap();
        let enable = port_writes
            .iter()
            .position(|&(offset, value)| offset == portsc(1) && value & PORT_ENABLED != 0)
            .unwrap();
        assert!(
            power < reset && reset < enable,
            "power, then reset, then enable"
        );
    }

    /// A port with no device connected reports no connect and no status-change, and both ports
    /// read back powered after the power-on.
    #[test]
    fn an_empty_port_reports_no_connect() {
        let mut sim = Sim::new(0xC000);
        sim.set_portsc(1, 0);
        sim.set_portsc(2, 0);
        let mut uhci = Uhci::new(&mut sim, 0xC000);

        let mut steps = Vec::new();
        let up = bring_up_ports(&mut uhci, &mut |step| steps.push(step));

        assert_eq!(
            up,
            PortsUp {
                ports: ROOT_HUB_PORTS,
                connected: 0
            }
        );
        assert!(!steps.iter().any(|step| matches!(
            step,
            PortStep::Connected { .. } | PortStep::StatusChange { .. }
        )));
        assert_eq!(sim.read_word(0xC000 + portsc(1)) & PORT_POWER, PORT_POWER);
        assert_eq!(sim.read_word(0xC000 + portsc(2)) & PORT_POWER, PORT_POWER);
    }

    /// The port steps name their port, and print in the probe's style.
    #[test]
    fn the_port_steps_report_their_port() {
        assert_eq!(PortStep::Powered { port: 2 }.port(), 2);
        assert_eq!(
            PortStep::Enabled {
                port: 1,
                enabled: true
            }
            .port(),
            1
        );
        assert_eq!(format!("{}", PortStep::Powered { port: 1 }), "powered");
        assert_eq!(
            format!(
                "{}",
                PortStep::Status {
                    port: 1,
                    status: 0x0101
                }
            ),
            "portsc 0x0101"
        );
        assert_eq!(
            format!(
                "{}",
                PortStep::Connected {
                    port: 1,
                    low_speed: true
                }
            ),
            "device connected (low speed)"
        );
        assert_eq!(
            format!("{}", PortStep::StatusChange { port: 1 }),
            "connect status change"
        );
        assert_eq!(
            format!(
                "{}",
                PortStep::Reset {
                    port: 1,
                    completed: false
                }
            ),
            "reset stuck"
        );
        assert_eq!(
            format!(
                "{}",
                PortStep::Enabled {
                    port: 1,
                    enabled: false
                }
            ),
            "not enabled"
        );
    }
}
