//! The i8042 keyboard controller and the PS/2 devices behind it, as Windows 2000's i8042prt drives
//! them: one driver for the controller's ports, built in.
//!
//! - [`controller`]: the ports, the status and configuration bits, the controller's own commands,
//!   the polled byte exchange bring-up runs on, and bring-up's controller part;
//! - [`keyboard`]: the PS/2 keyboard on IRQ 1, its lights, its interrupt and DPC;
//! - [`mouse`]: the PS/2 mouse on the auxiliary port and IRQ 12: its reset, the IntelliMouse knock,
//!   its interrupt and DPC;
//! - `packet`: the mouse's packets assembled from its bytes, as MOUSE_INPUT_DATA records;
//! - `ring`: the byte ring a service routine fills and its DPC empties, and the DPC's drain
//!   interlock;
//! - `sim` (host tests): a simulated controller with the devices behind it.

pub mod controller;
pub mod keyboard;
pub mod mouse;
mod packet;
mod ring;
#[cfg(test)]
mod sim;

// The names the rest of the kernel reaches the driver by.
#[cfg(target_arch = "x86")]
pub use controller::init;
#[cfg(target_arch = "x86")]
pub use controller::STATUS;
#[cfg(target_arch = "x86")]
pub use keyboard::{reset_machine, show_toggles};
#[cfg(target_arch = "x86")]
pub use ring::ByteRing;
