//! The hub class (USB 2.0 §11) over the landed control-transfer seam: the request framing
//! (bmRequestType/bRequest for the hub and port recipients), the feature selectors, the hub
//! class descriptor and per-port status layouts, the port paths a hub tree is reported with,
//! the steps the hub sequences report ([`HubStep`]), and [`HubIo`] — one external hub's
//! handles, whose methods are the hub-class control requests themselves.

use core::fmt;

use super::super::r#enum::{setup_packet, EnumStep};
use super::super::uhci::transfer::SETUP_BYTES;
use super::super::{Completion, CompletionStatus, HostController};

// --- The hub class (USB 2.0 §11): requests, feature selectors, descriptor, port status --------
//
// The bits below are the hub class's port status layout as GET_PORT_STATUS returns it
// (wPortStatus, with the change bits in a separate wPortChange word: PORT_RESET is bit 4 and
// PORT_POWER bit 8). They are neither the seam's controller-neutral root-port flags
// ([`crate::hw::usb::PORT_CURRENT_CONNECT` and friends]) nor any controller's own root-port
// register (UHCI's PORTSC lives in [`crate::hw::usb::uhci::port`]).

/// bDeviceClass of a hub.
pub const HUB_DEVICE_CLASS: u8 = 0x09;
/// bmRequestType: device to host, class request, device recipient (the hub itself answers:
/// the hub class descriptor).
pub const BM_CLASS_DEVICE_TO_HOST: u8 = 0xA0;
/// bmRequestType: device to host, class request, other recipient (a downstream port: its
/// status).
pub const BM_CLASS_DEVICE_TO_HOST_OTHER: u8 = 0xA3;
/// bmRequestType: host to device, class request, other recipient (a downstream port:
/// SET/CLEAR_FEATURE).
pub const BM_CLASS_HOST_TO_DEVICE: u8 = 0x23;
/// bRequest: GET_STATUS (the hub's or a port's).
pub const REQ_GET_STATUS: u8 = 0x00;
/// bRequest: CLEAR_FEATURE.
pub const REQ_CLEAR_FEATURE: u8 = 0x01;
/// bRequest: SET_FEATURE.
pub const REQ_SET_FEATURE: u8 = 0x03;
/// The hub class descriptor's type, in wValue's high byte.
pub const DESC_HUB: u16 = 0x29;

/// Feature selector: PORT_ENABLE.
pub const FEAT_PORT_ENABLE: u16 = 1;
/// Feature selector: PORT_OVER_CURRENT.
pub const FEAT_PORT_OVER_CURRENT: u16 = 3;
/// Feature selector: PORT_RESET.
pub const FEAT_PORT_RESET: u16 = 4;
/// Feature selector: PORT_POWER.
pub const FEAT_PORT_POWER: u16 = 8;
/// Feature selector: C_PORT_CONNECTION (clear the connect change).
pub const FEAT_C_PORT_CONNECTION: u16 = 16;
/// Feature selector: C_PORT_ENABLE.
pub const FEAT_C_PORT_ENABLE: u16 = 17;
/// Feature selector: C_PORT_OVER_CURRENT.
pub const FEAT_C_PORT_OVER_CURRENT: u16 = 19;
/// Feature selector: C_PORT_RESET.
pub const FEAT_C_PORT_RESET: u16 = 20;

/// The hub class's port status word: PORT_CONNECTION.
pub const HUB_PORT_CONNECTION: u16 = 1 << 0;
/// The hub class's port status word: PORT_ENABLE.
pub const HUB_PORT_ENABLE: u16 = 1 << 1;
/// The hub class's port status word: PORT_OVER_CURRENT.
pub const HUB_PORT_OVER_CURRENT: u16 = 1 << 3;
/// The hub class's port status word: PORT_RESET (the reset is in progress).
pub const HUB_PORT_RESET: u16 = 1 << 4;
/// The hub class's port status word: PORT_POWER.
pub const HUB_PORT_POWER: u16 = 1 << 8;
/// The hub class's port change word: C_PORT_CONNECTION.
pub const HUB_C_PORT_CONNECTION: u16 = 1 << 0;
/// The hub class's port change word: C_PORT_ENABLE.
pub const HUB_C_PORT_ENABLE: u16 = 1 << 1;
/// The hub class's port change word: C_PORT_OVER_CURRENT.
pub const HUB_C_PORT_OVER_CURRENT: u16 = 1 << 3;
/// The hub class's port change word: C_PORT_RESET.
pub const HUB_C_PORT_RESET: u16 = 1 << 4;

/// One downstream port's status/change word pair, as GET_PORT_STATUS returns it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct HubPortStatus {
    status: u16,
    change: u16,
}

impl HubPortStatus {
    /// The raw status/change words.
    pub const fn new(status: u16, change: u16) -> Self {
        HubPortStatus { status, change }
    }

    /// The raw port status word.
    pub const fn status(self) -> u16 {
        self.status
    }

    /// The raw port change word.
    pub const fn change(self) -> u16 {
        self.change
    }

    /// A device is connected to the port.
    pub const fn connected(self) -> bool {
        self.status & HUB_PORT_CONNECTION != 0
    }

    /// The port is enabled.
    pub const fn enabled(self) -> bool {
        self.status & HUB_PORT_ENABLE != 0
    }

    /// A port reset is in progress.
    pub const fn resetting(self) -> bool {
        self.status & HUB_PORT_RESET != 0
    }

    /// The port is powered.
    pub const fn powered(self) -> bool {
        self.status & HUB_PORT_POWER != 0
    }

    /// The port is in over-current.
    pub const fn over_current(self) -> bool {
        self.status & HUB_PORT_OVER_CURRENT != 0
    }

    /// The reset-completed change is latched.
    pub const fn reset_change(self) -> bool {
        self.change & HUB_C_PORT_RESET != 0
    }
}

/// The most downstream ports one hub level brings up: bNbrPorts is clamped to this when the hub
/// class descriptor is read, so the per-port loops (and the requests they send) stay bounded
/// whatever the descriptor says.
pub const MAX_TRACKED_PORTS: u8 = 32;

/// An external hub that enumerated: the address it was assigned and its hub class descriptor's
/// headline fields.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct HubInfo {
    /// The address the hub enumerated at.
    pub address: u8,
    /// bNbrPorts, clamped to [`MAX_TRACKED_PORTS`]: the downstream port count the driver works
    /// with.
    pub ports: u8,
    /// wHubCharacteristics.
    pub characteristics: u16,
}

// --- The port path: from a root-hub port down through hubs to a device ---------------------------

/// How deep a device can sit: the root port plus up to three hub levels.
pub const MAX_HUB_DEPTH: usize = 4;

/// The path from a root-hub port down through hubs to a device: each element one 1-based port
/// number, the first the root-hub port. Printed as `1.3` and friends.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct PortPath {
    ports: [u8; MAX_HUB_DEPTH],
    len: u8,
}

impl PortPath {
    /// The path of a device sitting on root-hub `port`.
    pub const fn root(port: u8) -> Self {
        let mut ports = [0u8; MAX_HUB_DEPTH];
        ports[0] = port;
        PortPath { ports, len: 1 }
    }

    /// The path one level deeper, through downstream `port` of this path. None when the path
    /// is already at the depth cap.
    pub const fn child(&self, port: u8) -> Option<Self> {
        if self.len as usize >= MAX_HUB_DEPTH {
            return None;
        }
        let mut ports = self.ports;
        ports[self.len as usize] = port;
        Some(PortPath {
            ports,
            len: self.len + 1,
        })
    }

    /// The port the path ends at (1-based).
    pub const fn port(&self) -> u8 {
        self.ports[self.len as usize - 1]
    }

    /// How many levels the path has.
    pub const fn len(&self) -> u8 {
        self.len
    }

    /// The path's port numbers, root first.
    pub fn as_slice(&self) -> &[u8] {
        &self.ports[..self.len as usize]
    }
}

impl fmt::Display for PortPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, port) in self.as_slice().iter().enumerate() {
            if i > 0 {
                f.write_str(".")?;
            }
            write!(f, "{port}")?;
        }
        Ok(())
    }
}

// --- The external hub's steps, reported as the sequences run -------------------------------------

/// One external-hub step, reported as the sequence runs. `path` is the step's own port path:
/// the hub's path for [`HubStep::HubDescriptor`], the hub's path plus the downstream port for
/// the per-port steps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HubStep {
    /// The hub class descriptor was read.
    HubDescriptor {
        /// The hub's path.
        path: PortPath,
        /// The hub's address.
        address: u8,
        /// bNbrPorts.
        ports: u8,
        /// wHubCharacteristics.
        characteristics: u16,
    },
    /// A downstream port was powered on.
    PortPower {
        /// The port's path.
        path: PortPath,
        /// The downstream port (1-based).
        port: u8,
    },
    /// A downstream port's status/change as read (the status-change path, polled).
    PortStatus {
        /// The port's path.
        path: PortPath,
        /// The downstream port (1-based).
        port: u8,
        /// The port status word.
        status: u16,
        /// The port change word.
        change: u16,
    },
    /// The port's change bits as found (cleared right after).
    PortChange {
        /// The port's path.
        path: PortPath,
        /// The downstream port (1-based).
        port: u8,
        /// The port change word.
        change: u16,
    },
    /// A device is connected to the downstream port.
    PortConnected {
        /// The port's path.
        path: PortPath,
        /// The downstream port (1-based).
        port: u8,
    },
    /// The downstream port is in over-current; it is reported and left alone.
    PortOverCurrent {
        /// The port's path.
        path: PortPath,
        /// The downstream port (1-based).
        port: u8,
    },
    /// The downstream port's reset completed or not.
    PortReset {
        /// The port's path.
        path: PortPath,
        /// The downstream port (1-based).
        port: u8,
        /// Whether the reset completed.
        completed: bool,
    },
    /// The downstream port is enabled after the reset, or not.
    PortEnabled {
        /// The port's path.
        path: PortPath,
        /// The downstream port (1-based).
        port: u8,
        /// Whether the port is enabled.
        enabled: bool,
    },
    /// The downstream port was disabled (CLEAR_FEATURE PORT_ENABLE): its device did not
    /// finish enumerating, or its reset never completed.
    PortDisabled {
        /// The port's path.
        path: PortPath,
        /// The downstream port (1-based).
        port: u8,
    },
    /// A device found on a downstream port, about to be enumerated.
    DownstreamDevice {
        /// The port's path.
        path: PortPath,
        /// The downstream port (1-based).
        port: u8,
    },
    /// A hub-class step failed: the transfer did not complete cleanly.
    Failed {
        /// The path the sequence was working at.
        path: PortPath,
        /// What the sequence was doing.
        at: &'static str,
    },
}

impl HubStep {
    /// The path of the port (or hub) the step is about.
    pub const fn path(&self) -> PortPath {
        match self {
            HubStep::HubDescriptor { path, .. }
            | HubStep::PortPower { path, .. }
            | HubStep::PortStatus { path, .. }
            | HubStep::PortChange { path, .. }
            | HubStep::PortConnected { path, .. }
            | HubStep::PortOverCurrent { path, .. }
            | HubStep::PortReset { path, .. }
            | HubStep::PortEnabled { path, .. }
            | HubStep::PortDisabled { path, .. }
            | HubStep::DownstreamDevice { path, .. }
            | HubStep::Failed { path, .. } => *path,
        }
    }
}

impl fmt::Display for HubStep {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HubStep::HubDescriptor {
                ports,
                characteristics,
                ..
            } => write!(
                f,
                "hub descriptor: {ports} port(s), characteristics {characteristics:#06x}"
            ),
            HubStep::PortPower { .. } => f.write_str("powered"),
            HubStep::PortStatus { status, change, .. } => {
                write!(f, "port status {status:#06x} change {change:#06x}")
            }
            HubStep::PortChange { change, .. } => write!(f, "status change {change:#06x}"),
            HubStep::PortConnected { .. } => f.write_str("device connected"),
            HubStep::PortOverCurrent { .. } => f.write_str("over-current"),
            HubStep::PortReset { completed, .. } => {
                write!(f, "reset {}", if *completed { "done" } else { "stuck" })
            }
            HubStep::PortEnabled { enabled, .. } => {
                write!(f, "{}", if *enabled { "enabled" } else { "not enabled" })
            }
            HubStep::PortDisabled { .. } => f.write_str("disabled"),
            HubStep::DownstreamDevice { .. } => f.write_str("device found"),
            HubStep::Failed { at, .. } => write!(f, "failed at {at}"),
        }
    }
}

// --- The hub-class requests over the landed control seam
// ------------------------------------------

/// One external hub's handles, passed down its sequence: the controller the transfers run on,
/// the hub's own port path and assigned address, the step report and the completion pump. The
/// hub-class requests are its methods, so each carries only its own fields.
pub struct HubIo<'a, HC: HostController + ?Sized> {
    /// The controller the transfers run on.
    pub controller: &'a mut HC,
    /// The hub's own port path.
    pub path: PortPath,
    /// The hub's assigned address.
    pub address: u8,
    /// The hub-step report.
    pub report: &'a mut dyn FnMut(HubStep),
    /// The pump run between completion polls.
    pub pump: &'a mut dyn FnMut(&mut HC),
}

/// One hub-class request's SETUP fields (all but wLength, which comes from the buffer).
pub struct HubRequest {
    /// bmRequestType.
    pub bm_request_type: u8,
    /// bRequest.
    pub b_request: u8,
    /// wValue.
    pub w_value: u16,
    /// wIndex (the port for port-directed requests, 0 for hub-wide ones).
    pub w_index: u16,
}

impl<HC: HostController + ?Sized> HubIo<'_, HC> {
    /// Run one hub-class control request to the hub: build the SETUP packet at the buffer's
    /// start (the rest of the buffer is the DATA stage) and run the transfer through the
    /// landed control seam ([`super::super::r#enum::control_transfer`]), mapping a failure onto
    /// [`HubStep::Failed`]. The completion, or None when the transfer failed.
    fn request(
        &mut self,
        request: HubRequest,
        buffer: &mut [u8],
        data_in: bool,
        at: &'static str,
    ) -> Option<Completion> {
        let w_length = buffer.len().saturating_sub(SETUP_BYTES) as u16;
        buffer[..SETUP_BYTES].copy_from_slice(&setup_packet(
            request.bm_request_type,
            request.b_request,
            request.w_value,
            request.w_index,
            w_length,
        ));
        let Self {
            controller,
            path,
            address,
            report,
            pump,
        } = self;
        let path = *path;
        let mut map = |step: EnumStep| {
            if let EnumStep::Failed { at } = step {
                report(HubStep::Failed { path, at });
            }
        };
        super::super::r#enum::control_transfer(
            &mut **controller,
            *address,
            buffer,
            data_in,
            at,
            &mut map,
            &mut **pump,
        )
    }

    /// Read the hub class descriptor (GET_DESCRIPTOR, hub class type, 8 bytes): the hub's
    /// downstream port count (bNbrPorts clamped to [`MAX_TRACKED_PORTS`]) and
    /// wHubCharacteristics, reported as [`HubStep::HubDescriptor`]. None when the transfer
    /// failed.
    pub fn descriptor(&mut self) -> Option<HubInfo> {
        let mut buffer = [0u8; SETUP_BYTES + 8];
        let completion = self.request(
            HubRequest {
                bm_request_type: BM_CLASS_DEVICE_TO_HOST,
                b_request: super::super::r#enum::REQ_GET_DESCRIPTOR,
                w_value: DESC_HUB << 8,
                w_index: 0,
            },
            &mut buffer,
            true,
            "get hub descriptor",
        )?;
        if completion.status != CompletionStatus::Completed || completion.transferred < 8 {
            (self.report)(HubStep::Failed {
                path: self.path,
                at: "get hub descriptor",
            });
            return None;
        }
        let desc = &buffer[SETUP_BYTES..];
        let info = HubInfo {
            address: self.address,
            ports: desc[2].min(MAX_TRACKED_PORTS),
            characteristics: super::super::r#enum::le16(desc, 3),
        };
        let path = self.path;
        (self.report)(HubStep::HubDescriptor {
            path,
            address: info.address,
            ports: info.ports,
            characteristics: info.characteristics,
        });
        Some(info)
    }

    /// Read one downstream port's status/change (GET_STATUS, class, port recipient: the 4-byte
    /// word pair). None when the transfer failed.
    pub fn port_status(&mut self, port: u8) -> Option<HubPortStatus> {
        let mut buffer = [0u8; SETUP_BYTES + 4];
        let completion = self.request(
            HubRequest {
                bm_request_type: BM_CLASS_DEVICE_TO_HOST_OTHER,
                b_request: REQ_GET_STATUS,
                w_value: 0,
                w_index: u16::from(port),
            },
            &mut buffer,
            true,
            "get port status",
        )?;
        if completion.status != CompletionStatus::Completed || completion.transferred < 4 {
            let path = self.path;
            (self.report)(HubStep::Failed {
                path,
                at: "get port status",
            });
            return None;
        }
        let desc = &buffer[SETUP_BYTES..];
        Some(HubPortStatus::new(
            super::super::r#enum::le16(desc, 0),
            super::super::r#enum::le16(desc, 2),
        ))
    }

    /// SET_FEATURE on a downstream port (PORT_POWER, PORT_RESET, ...). True when the hub
    /// acknowledged it.
    pub(crate) fn set_port_feature(&mut self, port: u8, feature: u16, at: &'static str) -> bool {
        let mut buffer = [0u8; SETUP_BYTES];
        match self.request(
            HubRequest {
                bm_request_type: BM_CLASS_HOST_TO_DEVICE,
                b_request: REQ_SET_FEATURE,
                w_value: feature,
                w_index: u16::from(port),
            },
            &mut buffer,
            false,
            at,
        ) {
            Some(completion) if completion.status == CompletionStatus::Completed => true,
            // The transfer ran but the hub did not acknowledge (stall, error): report it.
            Some(_) => {
                let path = self.path;
                (self.report)(HubStep::Failed { path, at });
                false
            }
            // The submission was refused or never completed: the request already reported it.
            None => false,
        }
    }

    /// CLEAR_FEATURE on a downstream port (PORT_ENABLE, or one of the C_PORT_* change
    /// selectors). True when the hub acknowledged it.
    pub(crate) fn clear_port_feature(&mut self, port: u8, feature: u16) -> bool {
        let mut buffer = [0u8; SETUP_BYTES];
        self.request(
            HubRequest {
                bm_request_type: BM_CLASS_HOST_TO_DEVICE,
                b_request: REQ_CLEAR_FEATURE,
                w_value: feature,
                w_index: u16::from(port),
            },
            &mut buffer,
            false,
            "clear port change",
        )
        .is_some_and(|completion| completion.status == CompletionStatus::Completed)
    }

    /// Clear the port change bits the hub latched: one CLEAR_FEATURE per set C_PORT_* bit.
    pub(crate) fn clear_port_changes(&mut self, port: u8, change: u16) {
        const CHANGE_FEATURES: [(u16, u16); 4] = [
            (HUB_C_PORT_CONNECTION, FEAT_C_PORT_CONNECTION),
            (HUB_C_PORT_ENABLE, FEAT_C_PORT_ENABLE),
            (HUB_C_PORT_OVER_CURRENT, FEAT_C_PORT_OVER_CURRENT),
            (HUB_C_PORT_RESET, FEAT_C_PORT_RESET),
        ];
        for (change_bit, feature) in CHANGE_FEATURES {
            if change & change_bit != 0 {
                self.clear_port_feature(port, feature);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::format;

    use super::*;

    /// The port path pins the tree shape: root, children, the depth cap, and the `1.3` print.
    #[test]
    fn the_port_path_pins_the_tree_shape_and_prints_dot_separated() {
        let root = PortPath::root(2);
        assert_eq!(root.len(), 1);
        assert_eq!(root.port(), 2);
        assert_eq!(root.as_slice(), &[2]);
        let child = root.child(3).expect("depth 2 fits");
        assert_eq!(child.len(), 2);
        assert_eq!(child.port(), 3);
        assert_eq!(child.as_slice(), &[2, 3]);
        let grandchild = child.child(1).expect("depth 3 fits");
        assert_eq!(grandchild.as_slice(), &[2, 3, 1]);
        let deep = grandchild.child(4).expect("depth 4 fits");
        assert_eq!(deep.as_slice(), &[2, 3, 1, 4]);
        assert_eq!(
            deep.child(1),
            None,
            "the depth cap (root plus three hub levels) stops the path"
        );
        assert_eq!(format!("{root}"), "2");
        assert_eq!(format!("{child}"), "2.3");
        assert_eq!(format!("{deep}"), "2.3.1.4");
    }

    /// The hub port status decodes the hub class's bits, and the hub steps name their path and
    /// print in the probe's style.
    #[test]
    fn the_hub_port_status_and_steps_decode_and_print() {
        let status = HubPortStatus::new(
            HUB_PORT_CONNECTION
                | HUB_PORT_ENABLE
                | HUB_PORT_OVER_CURRENT
                | HUB_PORT_RESET
                | HUB_PORT_POWER,
            HUB_C_PORT_CONNECTION | HUB_C_PORT_ENABLE | HUB_C_PORT_OVER_CURRENT | HUB_C_PORT_RESET,
        );
        assert!(status.connected());
        assert!(status.enabled());
        assert!(status.over_current());
        assert!(status.resetting());
        assert!(status.powered());
        assert!(status.reset_change());
        assert_eq!(status.status(), 0x011B);
        assert_eq!(status.change(), 0x001B);
        let empty = HubPortStatus::new(0, 0);
        assert!(!empty.connected() && !empty.enabled() && !empty.powered());

        let path = PortPath::root(1).child(2).unwrap();
        assert_eq!(
            HubStep::HubDescriptor {
                path,
                address: 1,
                ports: 4,
                characteristics: 0
            }
            .path(),
            path
        );
        assert_eq!(
            format!(
                "{}",
                HubStep::HubDescriptor {
                    path,
                    address: 1,
                    ports: 4,
                    characteristics: 0x0009
                }
            ),
            "hub descriptor: 4 port(s), characteristics 0x0009"
        );
        assert_eq!(
            format!("{}", HubStep::PortPower { path, port: 2 }),
            "powered"
        );
        assert_eq!(
            format!(
                "{}",
                HubStep::PortStatus {
                    path,
                    port: 2,
                    status: 0x0101,
                    change: 0x0001
                }
            ),
            "port status 0x0101 change 0x0001"
        );
        assert_eq!(
            format!(
                "{}",
                HubStep::PortChange {
                    path,
                    port: 2,
                    change: 0x0011
                }
            ),
            "status change 0x0011"
        );
        assert_eq!(
            format!("{}", HubStep::PortConnected { path, port: 2 }),
            "device connected"
        );
        assert_eq!(
            format!("{}", HubStep::PortOverCurrent { path, port: 2 }),
            "over-current"
        );
        assert_eq!(
            format!(
                "{}",
                HubStep::PortReset {
                    path,
                    port: 2,
                    completed: true
                }
            ),
            "reset done"
        );
        assert_eq!(
            format!(
                "{}",
                HubStep::PortEnabled {
                    path,
                    port: 2,
                    enabled: false
                }
            ),
            "not enabled"
        );
        assert_eq!(
            format!("{}", HubStep::DownstreamDevice { path, port: 2 }),
            "device found"
        );
        assert_eq!(
            format!("{}", HubStep::PortDisabled { path, port: 2 }),
            "disabled"
        );
        assert_eq!(HubStep::PortDisabled { path, port: 2 }.path(), path);
        assert_eq!(
            format!(
                "{}",
                HubStep::Failed {
                    path,
                    at: "get port status"
                }
            ),
            "failed at get port status"
        );
    }
}
