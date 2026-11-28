//! user32's seam to the rest of the system: ntdll, kernel32 and gdi32 imported by name as Windows
//! 2000's user32 imports them, win32k's services through user32's own stubs (as Windows 2000's
//! user32 enters the kernel itself), the process heap through the PEB, and the memory probe its
//! stub routine reads arguments through (its import table holds no memory query). The host tests
//! replace the imports with stand-ins of the same shape ([`host`]).
//!
//! Each import is wrapped once here in a safe function over references and slices, a service's
//! failure an `Err` of its status: the DLL's only `unsafe` for an import is here. Memory a service
//! writes for the caller is a [`UserBuffer`], handed to the kernel unread; memory it only reads, or
//! writes as a structure the caller gave the address of, is handed over as its address (`usize`,
//! zero for none), never dereferenced here. The window procedures and callbacks the program
//! registered are called here too ([`call_procedure`], [`call_monitor_procedure`]): the kernel
//! answers their addresses, it never calls them itself.
//!
//! One import is not Windows 2000's: ntdll's DbgPrint, which the stub routine logs through
//! (`scripts/compat.py` tolerates exactly that one, for the stubs' log line).

#[cfg(test)]
use host as raw;
#[cfg(test)]
pub use host::Probed;
/// The caller's memory as the stub routine reads it: probed byte by byte.
#[cfg(all(target_arch = "x86", not(test)))]
pub use rtl::probe::Probed;

#[cfg(all(target_arch = "x86", not(test)))]
mod raw;

mod clipboard;
mod display;
mod gdi32;
mod input;
mod kernel32;
mod memory;
mod menus;
mod messages;
mod ntdll;
mod paint;
mod windows;

pub use clipboard::*;
pub use display::*;
pub use gdi32::*;
pub use input::*;
pub use kernel32::*;
pub use memory::*;
pub use menus::*;
pub use messages::*;
pub use ntdll::*;
pub use paint::*;
pub use windows::*;

/// The host tests' imports: stand-ins with the imports' shapes, recording what they were given,
/// and a window manager of their own behind the services ([`host::Wm`]).
#[cfg(test)]
#[allow(non_snake_case)]
pub mod host;
