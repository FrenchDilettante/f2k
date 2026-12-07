//! The hardware layer: the programmable devices the kernel drives.
//!
//! Port I/O, the 8259A interrupt controller pair, the 8254 interval timer, the CMOS real-time
//! clock, the IDE disk controller, the i8042 keyboard controller and the PS/2 keyboard and mouse
//! behind it, the COM1 serial port, the PCI bus (enumerated at boot through the config
//! address/data ports behind the [`pci::ConfigIo`] seam), the VGA text screen, and the display
//! driver's framebuffer (the graphics screen, set from user mode): a VBE mode on a BIOS boot, the
//! GOP's on a UEFI boot ([`gop`]). The programmable devices reach their registers through the
//! [`portio::Io`] abstraction, so their logic is identical on target (real ports) and in the host
//! tests (a simulated register file).
//!
//! The system hardware among them — the port space, the interrupt controller pair, the interval
//! timer, the real-time clock and the display's framebuffer (VBE and GOP) — sits behind the
//! hardware abstraction layer's interface ([`crate::hal`]). Outside that interface and those
//! modules, the kernel names `portio`, `pic`, `pit`, `rtc`, `vbe` and `gop` only in the exceptions
//! the layer's audit lists. The device drivers — `ide`, `i8042`, `serial` and `vga` — are called
//! directly, and reach their registers through the layer's port space. The USB host controller
//! driver ([`usb`]) is bound to its PCI nodes when the device tree is filled.

pub mod gop;
pub mod i8042;
pub mod ide;
pub mod ioapic;
pub mod lapic;
pub mod pci;
pub mod pic;
pub mod pit;
pub mod portio;
pub mod rtc;
// The debug port's UART: only a build with the debug port has one (crate::log).
#[cfg(any(test, feature = "debugport"))]
pub mod serial;
pub mod usb;
pub mod vbe;
pub mod vga;
