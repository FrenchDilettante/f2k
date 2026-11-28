//! gdi32's seam to the rest of the system: what its code calls, imported by name as Windows 2000's
//! gdi32 imports it (ntdll, kernel32 and user32), win32k's services through gdi32's own stubs (as
//! Windows 2000's gdi32 enters the kernel itself), the process heap through the PEB, and the
//! memory probe its stub routine reads arguments through. The host tests replace the imports with
//! stand-ins of the same shape ([`host`]).
//!
//! Each import is wrapped once here in a safe function over references and slices, a service's
//! failure an `Err` of its status; the only `unsafe` the rest of the DLL's code reaches for an
//! import is here. The caller's memory a service reads or writes is handed to the kernel by
//! address, unread (a [`Caller`]): the kernel reaches it through its fault-tolerant copies.
//!
//! A failed service's status becomes the last error through rtl's table (Windows 2000's gdi32
//! imports no RtlNtStatusToDosError: its win32k sets the last error itself). One import is not
//! Windows 2000's: ntdll's DbgPrint, which the stub routine logs through (`scripts/compat.py`
//! tolerates exactly that one, for the stubs' log line).

use rtl::heap::HEAP_ZERO_MEMORY;

#[cfg(all(target_arch = "x86", not(test)))]
mod raw;

#[cfg(test)]
use host as raw;
#[cfg(test)]
pub use host::Probed;
/// The caller's memory as the stub routine reads it: probed byte by byte.
#[cfg(all(target_arch = "x86", not(test)))]
pub use rtl::probe::Probed;

/// An address in the caller's memory (or this DLL's own, lent for the call), handed to a service
/// unread: the kernel reads or writes it through its fault-tolerant copies (a bad address fails
/// the service), and nothing here dereferences it. Zero for none.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Caller(pub usize);

impl Caller {
    /// No memory: a null address.
    pub const NONE: Caller = Caller(0);

    /// This DLL's own `value`, lent to the service for the call.
    pub fn of<T>(value: &T) -> Caller {
        Caller(core::ptr::from_ref(value) as usize)
    }

    /// This DLL's own `value`, lent to the service to write.
    pub fn of_mut<T>(value: &mut T) -> Caller {
        Caller(core::ptr::from_mut(value) as usize)
    }
}

/// The process heap, through this DLL's imports (RtlAllocateHeap and RtlFreeHeap on the PEB's
/// ProcessHeap).
pub struct ProcessHeap;

impl rtl::heap::ProcessHeap for ProcessHeap {
    fn allocate(size: usize) -> *mut u8 {
        // SAFETY: a plain allocation.
        unsafe { raw::RtlAllocateHeap(raw::process_heap(), HEAP_ZERO_MEMORY, size) }
    }

    unsafe fn free(block: *mut u8) {
        // SAFETY: the caller's contract: a block of the process heap this DLL took, freed once.
        unsafe { raw::RtlFreeHeap(raw::process_heap(), 0, block) };
    }
}

/// A zeroed block of the process heap, freed when dropped.
pub type HeapBlock = rtl::heap::Block<ProcessHeap>;

mod bitmaps;
mod dc;
mod draw;
mod font_files;
mod fonts;
mod regions;
mod system;
mod text;

pub use bitmaps::*;
pub use dc::*;
pub use draw::*;
pub use font_files::*;
pub use fonts::*;
pub use regions::*;
pub use system::*;
pub use text::*;

/// The host tests' imports: stand-ins with the imports' shapes, recording what they were given.
#[cfg(test)]
#[allow(non_snake_case)]
pub mod host;
